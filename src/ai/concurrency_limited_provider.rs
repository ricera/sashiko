// Copyright 2026 The Sashiko Authors
//
// Licensed under the Apache License, Version 2.0 (the "License");
// you may not use this file except in compliance with the License.
// You may obtain a copy of the License at
//
//     https://www.apache.org/licenses/LICENSE-2.0
//
// Unless required by applicable law or agreed to in writing, software
// distributed under the License is distributed on an "AS IS" BASIS,
// WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
// See the License for the specific language governing permissions and
// limitations under the License.

//! A pass-through [`AiProvider`] decorator that caps the number of concurrent
//! `generate_content` calls against a shared semaphore.
//!
//! A review fans its analysis stages out concurrently, so a single patch can
//! issue one model call per stage at once, and the worker reviews several
//! patches in parallel on top of that. The daemon bounds this globally with its
//! own LLM semaphore, but a worker running reviews in-process has nothing in
//! front of it. Sharing one semaphore across every provider the run creates
//! turns `[review] concurrency` into a real ceiling on in-flight model calls.

use std::sync::Arc;

use anyhow::Result;
use async_trait::async_trait;
use tokio::sync::Semaphore;

use crate::ai::{AiProvider, AiRequest, AiResponse, CacheStats, ProviderCapabilities};

/// How many concurrent model calls a review `concurrency` allows.
///
/// Derived from the shape of a review workflow: its analysis stages run as one
/// parallel fan-out, whose width the planning stage chooses per patch, followed
/// by consolidation stages that run sequentially. An active review therefore
/// averages roughly three concurrent calls, so scaling to `concurrency * 3`
/// saturates model capacity while worktrees and worker processes stay gated at
/// `concurrency` itself. The factor is empirical rather than a bound the
/// workflow guarantees.
///
/// A configuration asking for no parallelism stays fully serial rather than
/// being widened.
pub fn llm_permits(concurrency: usize) -> usize {
    if concurrency < 2 { 1 } else { concurrency * 3 }
}

/// Notified when a request has to wait before it can reach the model, and
/// again once it is on its way.
///
/// The wait is otherwise invisible. A stage queued behind its siblings, or
/// backing off after a rate limit, looks exactly like a stage waiting on a slow
/// model, and the three call for different responses: raise the concurrency,
/// check the quota, or be patient. Only the layers that impose the waits know
/// which of them is happening.
pub trait SlotObserver: Send + Sync {
    /// The request is blocked because every permit is taken.
    fn queued(&self, request: &AiRequest);
    /// The wait is over, so the time from here really is the model's.
    fn running(&self, request: &AiRequest);
    /// The request is backing off after a rate limit or a transient error, and
    /// will retry in `retry_in`. Reported by
    /// [`crate::ai::backoff_provider::BackoffProvider`]; ignored by default.
    fn backing_off(&self, _request: &AiRequest, _retry_in: std::time::Duration) {}
}

/// Limits concurrent model calls to the permits of a shared semaphore. All
/// other behaviour is delegated unchanged to the inner provider.
pub struct ConcurrencyLimitedProvider {
    inner: Arc<dyn AiProvider>,
    semaphore: Arc<Semaphore>,
    budget: Option<Arc<dyn crate::ai::backoff_provider::RetryBudget>>,
    quota: Option<Arc<crate::ai::quota::QuotaManager>>,
    observer: Option<Arc<dyn SlotObserver>>,
}

impl ConcurrencyLimitedProvider {
    /// The semaphore is shared, so every provider built from it draws on the
    /// same pool of permits.
    pub fn new(inner: Arc<dyn AiProvider>, semaphore: Arc<Semaphore>) -> Self {
        Self {
            inner,
            semaphore,
            budget: None,
            quota: None,
            observer: None,
        }
    }

    pub fn with_budget(
        mut self,
        budget: Option<Arc<dyn crate::ai::backoff_provider::RetryBudget>>,
    ) -> Self {
        self.budget = budget;
        self
    }

    pub fn with_quota(mut self, quota: Option<Arc<crate::ai::quota::QuotaManager>>) -> Self {
        self.quota = quota;
        self
    }

    /// Reports slot waits to `observer`. Without one the limiter is silent, as
    /// it is for a local review that has nowhere to report to.
    pub fn with_observer(mut self, observer: Arc<dyn SlotObserver>) -> Self {
        self.observer = Some(observer);
        self
    }
}

#[async_trait]
impl AiProvider for ConcurrencyLimitedProvider {
    async fn generate_content(&self, request: AiRequest) -> Result<AiResponse> {
        // A request that has to wait for a slot is reported as queued, once,
        // and as running when it has one. A free slot is tried without
        // blocking first, so the common case costs no report at all.
        let mut queued = false;
        let _permit = {
            let _wait_guard = self.budget.as_ref().map(|b| {
                b.on_wait_start();
                crate::ai::backoff_provider::QuotaWaitGuard(b.as_ref())
            });

            loop {
                if let Some(quota) = &self.quota {
                    quota.wait_for_cooldown().await;
                }
                if let Some(budget) = &self.budget {
                    budget.check()?;
                }

                let permit = match self.semaphore.try_acquire() {
                    Ok(permit) => permit,
                    Err(_) => {
                        if !queued {
                            queued = true;
                            if let Some(observer) = &self.observer {
                                observer.queued(&request);
                            }
                        }
                        self.semaphore
                            .acquire()
                            .await
                            .map_err(|e| anyhow::anyhow!("concurrency semaphore closed: {e}"))?
                    }
                };

                if let Some(quota) = &self.quota {
                    let check = || {
                        if let Some(budget) = &self.budget {
                            budget.check()?;
                        }
                        Ok(())
                    };
                    match quota.wait_for_pacing_checked(check).await? {
                        Some(_) => break permit,
                        None => {
                            drop(permit);
                            continue;
                        }
                    }
                } else {
                    break permit;
                }
            }
        };

        if queued && let Some(observer) = &self.observer {
            observer.running(&request);
        }

        if let Some(budget) = &self.budget {
            budget.check()?;
        }
        let _active_guard = self.budget.as_ref().map(|b| {
            b.on_request_start();
            crate::ai::backoff_provider::RequestActiveGuard(b.as_ref())
        });
        struct AiInflightGuard;
        impl Drop for AiInflightGuard {
            fn drop(&mut self) {
                crate::metrics::dec_ai_inflight_requests();
            }
        }
        crate::metrics::inc_ai_inflight_requests();
        let _inflight_guard = AiInflightGuard;
        let call_started = std::time::Instant::now();
        let res = self.inner.generate_content(request).await;
        crate::metrics::observe_ai_request_duration(call_started.elapsed());
        if let Err(ref err) = res {
            crate::ai::backoff_provider::record_ai_error_metric(err);
        }
        res
    }

    fn handles_active_budget(&self) -> bool {
        self.budget.is_some() || self.inner.handles_active_budget()
    }

    fn handles_dispatch_gate(&self) -> bool {
        self.quota.is_some() || self.inner.handles_dispatch_gate()
    }

    fn handles_request_telemetry(&self) -> bool {
        true
    }

    fn map_cached_inner(
        &self,
        decorator: &mut Option<crate::ai::AiProviderDecorator>,
    ) -> Option<Arc<dyn AiProvider>> {
        let rewrapped = self.inner.map_cached_inner(decorator)?;
        Some(Arc::new(Self {
            inner: rewrapped,
            semaphore: self.semaphore.clone(),
            budget: self.budget.clone(),
            quota: self.quota.clone(),
            observer: self.observer.clone(),
        }))
    }

    fn get_capabilities(&self) -> ProviderCapabilities {
        self.inner.get_capabilities()
    }

    fn cache_identity(&self) -> String {
        self.inner.cache_identity()
    }

    fn cache_stats(&self) -> Option<CacheStats> {
        self.inner.cache_stats()
    }

    async fn forget(&self, request: &AiRequest) {
        self.inner.forget(request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_llm_permits_keeps_a_serial_configuration_serial() {
        // Widening these would defeat the point of asking for no parallelism,
        // which is what someone does to stay under a provider's limits.
        assert_eq!(llm_permits(0), 1);
        assert_eq!(llm_permits(1), 1);

        // Above that, calls are allowed to run wider than the worktrees are.
        assert_eq!(llm_permits(2), 6);
        assert_eq!(llm_permits(16), 48);
    }

    #[tokio::test]
    async fn test_concurrency_limited_provider_delegates_map_cached_inner() {
        use anyhow::Result;
        use async_trait::async_trait;

        struct MockCache {
            inner: Arc<dyn AiProvider>,
        }
        #[async_trait]
        impl AiProvider for MockCache {
            fn map_cached_inner(
                &self,
                decorator: &mut Option<crate::ai::AiProviderDecorator>,
            ) -> Option<Arc<dyn AiProvider>> {
                let f = decorator.take()?;
                Some(Arc::new(Self {
                    inner: f(self.inner.clone()),
                }))
            }
            async fn generate_content(&self, _request: AiRequest) -> Result<AiResponse> {
                Ok(AiResponse {
                    content: Some("from-cache".into()),
                    thought: None,
                    thought_signature: None,
                    tool_calls: None,
                    usage: None,
                    truncated: false,
                })
            }
            fn get_capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities {
                    model_name: "mock".into(),
                    context_window_size: 100,
                }
            }
        }

        struct MockNet;
        #[async_trait]
        impl AiProvider for MockNet {
            async fn generate_content(&self, _request: AiRequest) -> Result<AiResponse> {
                panic!("network called");
            }
            fn get_capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities {
                    model_name: "mock".into(),
                    context_window_size: 100,
                }
            }
        }

        let cache: Arc<dyn AiProvider> = Arc::new(MockCache {
            inner: Arc::new(MockNet),
        });
        let sem = Arc::new(Semaphore::new(1));
        let limited = Arc::new(ConcurrencyLimitedProvider::new(cache, sem));
        let decorated = crate::ai::decorate_uncached(limited, |p| {
            Arc::new(ConcurrencyLimitedProvider::new(
                p,
                Arc::new(Semaphore::new(0)),
            ))
        });
        let resp = tokio::time::timeout(
            std::time::Duration::from_secs(1),
            decorated.generate_content(AiRequest::default()),
        )
        .await
        .unwrap()
        .unwrap();
        assert_eq!(resp.content.as_deref(), Some("from-cache"));
    }

    #[tokio::test(start_paused = true)]
    async fn test_pacing_occurs_after_semaphore_acquire() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        use std::time::Duration;

        struct CountingMock {
            calls: AtomicUsize,
        }
        #[async_trait]
        impl AiProvider for CountingMock {
            async fn generate_content(&self, _request: AiRequest) -> Result<AiResponse> {
                self.calls.fetch_add(1, Ordering::SeqCst);
                Ok(AiResponse {
                    content: Some("ok".into()),
                    thought: None,
                    thought_signature: None,
                    tool_calls: None,
                    usage: None,
                    truncated: false,
                })
            }
            fn get_capabilities(&self) -> ProviderCapabilities {
                ProviderCapabilities {
                    model_name: "mock".into(),
                    context_window_size: 1000,
                }
            }
        }

        let inner = Arc::new(CountingMock {
            calls: AtomicUsize::new(0),
        });
        let sem = Arc::new(Semaphore::new(1));
        // max_rps = 2.0 -> 500ms pacing interval
        let quota = Arc::new(crate::ai::quota::QuotaManager::with_limits(Some(2.0), None));
        let provider = ConcurrencyLimitedProvider::new(inner.clone(), sem).with_quota(Some(quota));

        // First call goes through immediately
        let resp = provider
            .generate_content(AiRequest::default())
            .await
            .unwrap();
        assert_eq!(resp.content.as_deref(), Some("ok"));
        assert_eq!(inner.calls.load(Ordering::SeqCst), 1);

        // Second call must pace for 500ms
        let start = tokio::time::Instant::now();
        let resp2 = provider
            .generate_content(AiRequest::default())
            .await
            .unwrap();
        assert_eq!(resp2.content.as_deref(), Some("ok"));
        assert_eq!(inner.calls.load(Ordering::SeqCst), 2);
        assert!(tokio::time::Instant::now().duration_since(start) >= Duration::from_millis(500));
    }

    /// Answers each call only once the test releases it, so a second caller is
    /// provably still queued. A semaphore rather than a `Notify`, so a release
    /// that happens before a call starts waiting is not lost.
    struct GatedProvider {
        gate: Arc<Semaphore>,
    }

    #[async_trait]
    impl AiProvider for GatedProvider {
        async fn generate_content(&self, _request: AiRequest) -> Result<AiResponse> {
            self.gate.acquire().await?.forget();
            Ok(AiResponse {
                content: Some("ok".into()),
                thought: None,
                thought_signature: None,
                tool_calls: None,
                usage: None,
                truncated: false,
            })
        }

        fn get_capabilities(&self) -> ProviderCapabilities {
            ProviderCapabilities {
                model_name: "gated".into(),
                context_window_size: 1000,
            }
        }
    }

    #[derive(Default)]
    struct RecordingObserver {
        events: std::sync::Mutex<Vec<&'static str>>,
    }

    impl SlotObserver for RecordingObserver {
        fn queued(&self, _request: &AiRequest) {
            self.events.lock().unwrap().push("queued");
        }
        fn running(&self, _request: &AiRequest) {
            self.events.lock().unwrap().push("running");
        }
    }

    fn request() -> AiRequest {
        AiRequest {
            system: None,
            messages: Vec::new(),
            tools: None,
            temperature: None,
            response_format: None,
            context_tag: None,
            reasoning_effort: None,
            conversation_id: None,
        }
    }

    /// A request that waits for a slot says so, and says when the wait is over.
    ///
    /// Without this a stage queued behind its siblings reports "awaiting model",
    /// which is what a slow model reports -- and the two call for opposite
    /// responses.
    #[tokio::test]
    async fn test_a_queued_request_is_reported_as_queued() {
        let gate = Arc::new(Semaphore::new(0));
        let observer = Arc::new(RecordingObserver::default());
        // One permit, so the second caller cannot proceed until the first ends.
        let limiter = Arc::new(
            ConcurrencyLimitedProvider::new(
                Arc::new(GatedProvider { gate: gate.clone() }),
                Arc::new(Semaphore::new(1)),
            )
            .with_observer(observer.clone()),
        );

        let first = tokio::spawn({
            let limiter = limiter.clone();
            async move { limiter.generate_content(request()).await }
        });
        // Let the first call take the only permit and block on the gate.
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        let second = tokio::spawn({
            let limiter = limiter.clone();
            async move { limiter.generate_content(request()).await }
        });
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;

        assert_eq!(
            observer.events.lock().unwrap().as_slice(),
            ["queued"],
            "the second call is waiting for a slot and nothing has told anyone"
        );

        gate.add_permits(2);
        first.await.unwrap().unwrap();
        second.await.unwrap().unwrap();

        assert_eq!(
            observer.events.lock().unwrap().as_slice(),
            ["queued", "running"],
            "the wait has to be cleared, or the stage reads as queued forever"
        );
    }

    /// The common case costs nothing: a free slot is not worth reporting, and
    /// reporting it would churn the activity clock on every single request.
    #[tokio::test]
    async fn test_an_unqueued_request_is_not_reported() {
        let gate = Arc::new(Semaphore::new(1));
        let observer = Arc::new(RecordingObserver::default());
        let limiter = ConcurrencyLimitedProvider::new(
            Arc::new(GatedProvider { gate }),
            Arc::new(Semaphore::new(4)),
        )
        .with_observer(observer.clone());

        limiter.generate_content(request()).await.unwrap();

        assert!(
            observer.events.lock().unwrap().is_empty(),
            "a request that never waited has nothing to report"
        );
    }
}
