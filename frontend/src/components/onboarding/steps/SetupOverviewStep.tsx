import { toast } from 'sonner';
import React, { useEffect, useState } from 'react';
import { Cloud, HardDrive } from 'lucide-react';
import { Button } from '@/components/ui/button';
import { OnboardingContainer } from '../OnboardingContainer';
import { useOnboarding } from '@/contexts/OnboardingContext';
import { isMacOS, saveCloudPlaceholders } from '@/lib/cloud-onboarding';
import type { OnboardingSetupMode } from '@/types/onboarding';

export function SetupOverviewStep() {
  const { goNext, goToStep, setSetupMode, ensureDatabaseReady, cancelAndDeleteLocalDownloads, completeOnboarding } = useOnboarding();
  const [selectedMode, setSelectedMode] = useState<OnboardingSetupMode>('cloud');
  const [isMac, setIsMac] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState('');
  useEffect(() => { void isMacOS().then(setIsMac); }, []);
  const skip = async () => {
    setBusy(true); setError('');
    try {
      if (!await ensureDatabaseReady()) throw new Error('Database initialization failed');
      const cleanup = await cancelAndDeleteLocalDownloads();
      if (cleanup?.warningMessage) toast.warning(cleanup.warningMessage);
      await saveCloudPlaceholders(true);
      setSetupMode('cloud');
      if (await isMacOS()) goToStep(4);
      else { await completeOnboarding({ mode: 'cloud' }); window.location.reload(); }
    } catch (err) { setError(String(err)); } finally { setBusy(false); }
  };
  const choices = [
    { mode: 'cloud' as const, title: 'Cloud APIs', badge: '0 MB disk', icon: Cloud, description: 'Fastest setup, zero storage used. Transcribe with OpenRouter (microsoft/mai-transcribe-2.5) and summarize with OpenRouter, OpenAI, Claude, or Groq.' },
    { mode: 'local' as const, title: 'Local AI Models', badge: '~3.3 GB disk', icon: HardDrive, description: 'Runs offline on your Mac. Downloads Parakeet (~670 MB) and Built-in Summary (~2.6 GB).' },
  ];
  return <OnboardingContainer title="Choose how Meetily runs" description="Use cloud APIs with zero local downloads, or download local AI models to run offline." step={2} totalSteps={isMac ? 4 : 3}>
    <div className="mx-auto max-w-lg space-y-4">
      {choices.map(({ mode, title, badge, icon: Icon, description }) => <button key={mode} type="button" aria-pressed={selectedMode === mode} onClick={() => setSelectedMode(mode)} className={`w-full rounded-xl border bg-white p-5 text-left ${selectedMode === mode ? 'border-gray-900 ring-1 ring-gray-900' : 'border-gray-200'}`}>
        <span className="flex items-center gap-3"><Icon className="h-5 w-5" /><span className="font-medium">{title}</span><span className="ml-auto rounded bg-gray-100 px-2 py-1 text-xs">{badge}</span></span><span className="mt-2 block text-sm text-gray-600">{description}</span>
      </button>)}
      <Button disabled={busy} className="h-11 w-full bg-gray-900 text-white hover:bg-gray-800" onClick={() => { setSetupMode(selectedMode); goNext(); }}>{selectedMode === 'cloud' ? 'Set Up Cloud APIs' : 'Download Local Models'}</Button>
      <button type="button" disabled={busy} onClick={skip} className="w-full text-sm text-gray-600 underline">Skip setup and configure in Settings later</button>
      {error && <p role="alert" className="text-sm text-red-600">{error}</p>}
    </div>
  </OnboardingContainer>;
}
