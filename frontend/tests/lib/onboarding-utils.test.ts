import { expect, test } from 'bun:test';
import { reduceSummaryDownloadProgress, resolveReloadOnboardingStep } from '../../src/lib/onboarding-utils';

test('cancelled summary download clears active progress without spinning', () => {
  const result = reduceSummaryDownloadProgress({ status: 'downloading', progress: 0, downloadedMb: 6.6, totalMb: 2614, speedMbps: 2 }, { status: 'cancelled', progress: 0 });
  expect(result.status).toBe('cancelled');
  expect(result.downloadedMb).toBe(0);
  expect(result.speedMbps).toBe(0);
  expect(reduceSummaryDownloadProgress(result, { status: 'unknown', progress: 1 })).toEqual(result);
});

test('recovers an incomplete local step 3 with no downloaded models', () => {
  const saved = { completed: false, current_step: 3 };
  expect(resolveReloadOnboardingStep(saved, false, false)).toBe(2);
  expect(resolveReloadOnboardingStep(saved, true, false)).toBe(3);
  expect(resolveReloadOnboardingStep({ ...saved, setup_mode: 'cloud' }, false, false)).toBe(3);
  expect(resolveReloadOnboardingStep({ ...saved, completed: true }, false, false)).toBe(3);
});

test('late downloading progress cannot revive a cancelled summary', () => {
  const prev = { status: 'cancelled' as const, progress: 0, downloadedMb: 0, totalMb: 100, speedMbps: 0 };
  expect(reduceSummaryDownloadProgress(prev, { status: 'downloading', progress: 25 })).toEqual(prev);
});
