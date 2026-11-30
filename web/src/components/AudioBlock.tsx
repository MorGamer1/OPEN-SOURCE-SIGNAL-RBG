import { api } from '../api/client';
import type { AudioSource, AudioStatus } from '../api/types';
import { describeError, useToast } from '../state/toasts';
import { Lamp } from './ui';

const SOURCES: readonly { value: AudioSource; label: string; hint: string }[] = [
  { value: 'system', label: 'Sound playing on this computer', hint: 'Whatever comes out of your speakers or headphones' },
  { value: 'demo', label: 'Demo sound', hint: 'A made-up piece of music, to try the effect with nothing playing' },
];

/**
 * Shown with an effect that follows sound. Says what it is listening to, or why it is not, and lets you
 * pick the sound it follows. Listening only happens while such an effect is shown.
 */
export function AudioBlock({ audio }: { audio: AudioStatus | undefined }) {
  const toast = useToast();
  if (!audio) return null;
  const choose = (source: AudioSource) => {
    api.setAudioSource(source).catch((e: unknown) => toast(describeError(e)));
  };
  const state = audio.message ? 'fault' : audio.active ? 'lit' : 'wait';
  return (
    <section aria-label="Sound" className="grid gap-2 border-t border-hairline px-4 pt-3 pb-4">
      <h3 className="font-medium">Sound</h3>
      <p className="flex items-start gap-2" role="status">
        <span className="mt-1.5">
          <Lamp state={state} size={9} />
        </span>
        <span className={audio.message ? 'text-fault' : 'text-muted'}>
          {audio.message ?? (audio.active ? `Listening to ${audio.device ?? 'the sound'}. Play some music.` : 'Starting to listen…')}
        </span>
      </p>
      <fieldset className="grid gap-1">
        <legend className="mb-1 text-muted">Follow</legend>
        {SOURCES.map((s) => (
          <label key={s.value} className="flex items-center gap-2" title={s.hint}>
            <input type="radio" name="audio-source" checked={audio.source === s.value} onChange={() => choose(s.value)} />
            {s.label}
          </label>
        ))}
      </fieldset>
      <p className="text-meta text-muted">OpenLumen listens only while a layer that follows sound is shown.</p>
    </section>
  );
}
