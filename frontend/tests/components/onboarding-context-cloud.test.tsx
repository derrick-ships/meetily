import React from 'react';
import { afterAll, expect, mock, test } from 'bun:test';
import { act, create } from 'react-test-renderer';
const paths = ['@tauri-apps/api/core', '@tauri-apps/api/event'];
const originals = await Promise.all(paths.map(async path => [path, { ...await import(path) }] as const));
afterAll(() => { for (const [path, exports] of originals) mock.module(path, () => exports); });
const calls: Array<[string, unknown]> = [];
let responses: Record<string, unknown> = {};
let failures = new Set<string>();
mock.module('@tauri-apps/api/core', () => ({ invoke: async (name: string, args?: unknown) => { calls.push([name, args]); if (failures.has(name)) throw new Error('cleanup failed'); if (name in responses) return responses[name]; if (name === 'parakeet_get_available_models') return []; if (name === 'check_first_launch') return false; if (name === 'builtin_ai_get_recommended_model') return 'qwen3.5:4b'; return null; } }));
mock.module('@tauri-apps/api/event', () => ({ listen: async () => () => {} }));
const { OnboardingProvider, useOnboarding } = await import('../../src/contexts/OnboardingContext');
let finish: () => Promise<void>;
let current: ReturnType<typeof useOnboarding>;
function Consumer() { const context = useOnboarding(); current = context; finish = () => context.completeOnboarding({ mode: 'cloud' }); return null; }
test('cloud completion initializes database and does not start summary download', async () => {
  let renderer: ReturnType<typeof create>;
  await act(async () => { renderer = create(<OnboardingProvider><Consumer /></OnboardingProvider>); });
  await act(async () => { await finish(); });
  expect(calls).toContainEqual(['complete_onboarding', { model: null, setupMode: 'cloud' }]);
  expect(calls.some(([name]) => name === 'builtin_ai_download_model')).toBe(false);
  await act(async () => renderer!.unmount());
});

test('completed models are protected from cleanup', async () => {
  calls.length = 0; responses = { parakeet_get_available_models: [{ name: 'parakeet-tdt-0.6b-v3-int8', status: 'Available' }], builtin_ai_is_model_ready: true };
  let renderer: ReturnType<typeof create>;
  await act(async () => { renderer = create(<OnboardingProvider><Consumer /></OnboardingProvider>); });
  await act(async () => { await current.cancelAndDeleteLocalDownloads(); });
  expect(calls.some(([name]) => name === 'parakeet_delete_corrupted_model' || name === 'builtin_ai_delete_model')).toBe(false);
  await act(async () => renderer!.unmount()); responses = {};
});
test('cleanup returns warning when deletion fails', async () => {
  responses = {}; failures = new Set(['builtin_ai_delete_model']);
  let renderer: ReturnType<typeof create>;
  await act(async () => { renderer = create(<OnboardingProvider><Consumer /></OnboardingProvider>); });
  let result: Awaited<ReturnType<typeof current.cancelAndDeleteLocalDownloads>>;
  await act(async () => { result = await current.cancelAndDeleteLocalDownloads(); });
  expect(result!.hadPartialFailure).toBe(true); expect(result!.warningMessage).toBeTruthy();
  await act(async () => renderer!.unmount()); failures.clear();
});
test('reload recovers incomplete local downloads to step two without starting downloads', async () => {
  calls.length = 0; responses = { get_onboarding_status: { completed: false, current_step: 3, model_status: { parakeet: 'not_downloaded', summary: 'not_downloaded' } }, parakeet_has_available_models: false, builtin_ai_is_model_ready: false };
  let renderer: ReturnType<typeof create>;
  await act(async () => { renderer = create(<OnboardingProvider><Consumer /></OnboardingProvider>); });
  expect(current.currentStep).toBe(2);
  expect(calls.some(([name]) => name === 'parakeet_download_model' || name === 'builtin_ai_download_model')).toBe(false);
  await act(async () => renderer!.unmount()); responses = {};
});
test('cancellation repeats cleanup after an in-flight dispatch registers', async () => {
  calls.length = 0; responses = {};
  let renderer: ReturnType<typeof create>;
  await act(async () => { renderer = create(<OnboardingProvider><Consumer /></OnboardingProvider>); });
  await act(async () => { await current.startBackgroundDownloads({ includeParakeet: true, includeSummary: false, summaryModel: '' }); await current.cancelAndDeleteLocalDownloads(); });
  expect(calls.filter(([name]) => name === 'parakeet_cancel_download').length).toBeGreaterThanOrEqual(2);
  await act(async () => renderer!.unmount());
});
