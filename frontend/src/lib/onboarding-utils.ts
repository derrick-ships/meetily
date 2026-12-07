import type { OnboardingSetupMode } from '@/types/onboarding';

export function resolveReloadOnboardingStep(savedStatus: { completed: boolean; current_step: number; setup_mode?: OnboardingSetupMode }, parakeetReady: boolean, summaryReady: boolean): number {
  if (!savedStatus.completed && (savedStatus.setup_mode ?? 'local') === 'local' && savedStatus.current_step === 3 && !parakeetReady && !summaryReady) return 2;
  return savedStatus.current_step;
}

export type DownloadState = { status: 'waiting' | 'downloading' | 'completed' | 'cancelled' | 'error'; progress: number; downloadedMb: number; totalMb: number; speedMbps: number; error?: string };
export function reduceSummaryDownloadProgress(prev: DownloadState, payload: { status: string; progress: number; downloaded_mb?: number; total_mb?: number; speed_mbps?: number; error?: string }): DownloadState {
  if (prev.status === 'cancelled' && payload.status === 'downloading') return prev;
  if (payload.status === 'cancelled') return { ...prev, status: 'cancelled', progress: 0, downloadedMb: 0, speedMbps: 0 };
  if (payload.status === 'error') return { ...prev, status: 'error', speedMbps: 0, error: payload.error };
  if (payload.status === 'completed') return { ...prev, status: 'completed', progress: 100, downloadedMb: payload.downloaded_mb ?? prev.downloadedMb, totalMb: payload.total_mb ?? prev.totalMb, speedMbps: 0 };
  if (payload.status !== 'downloading') return prev;
  return { ...prev, status: 'downloading', progress: payload.progress, downloadedMb: payload.downloaded_mb ?? prev.downloadedMb, totalMb: payload.total_mb ?? prev.totalMb, speedMbps: payload.speed_mbps ?? prev.speedMbps, error: undefined };
}
