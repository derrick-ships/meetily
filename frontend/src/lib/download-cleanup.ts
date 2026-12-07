import { invoke } from '@tauri-apps/api/core';

export async function cancelAndRemovePartial(kind: 'parakeet' | 'summary', modelName: string): Promise<void> {
  const cancel = kind === 'parakeet' ? 'parakeet_cancel_download' : 'builtin_ai_cancel_download';
  const remove = kind === 'parakeet' ? 'parakeet_delete_corrupted_model' : 'builtin_ai_delete_model';
  let cancelError: unknown;
  let outcome: string | undefined;
  try { outcome = await invoke<string>(cancel, { modelName }); } catch (error) { cancelError = error; }
  let deleteError: unknown;
  const attempts = outcome === 'pending' ? 4 : 1;
  for (let i = 0; i < attempts; i++) {
    if (i) await new Promise(resolve => setTimeout(resolve, 750));
    try { await invoke(remove, { modelName }); deleteError = undefined; break; } catch (error) { deleteError = error; }
  }
  if (cancelError || deleteError) throw new Error(`Cleanup could not be completed: ${String(cancelError || deleteError)}`);
}

export const cleanupWarning = 'Some downloads could not be cancelled or removed. Partial files may still use disk space.';
