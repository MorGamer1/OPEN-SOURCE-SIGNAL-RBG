import type { EffectInfo } from '../api/types';
import { Lamp, PanelTitle } from './ui';

export function EffectList({ effects, currentId, onSelect }: { effects: EffectInfo[]; currentId: string; onSelect: (id: string) => void }) {
  const current = effects.find((e) => e.id === currentId);
  return (
    <section aria-labelledby="effects-title" className="border-b border-hairline pb-3">
      <PanelTitle id="effects-title">Effects</PanelTitle>
      <fieldset className="m-0 border-0 p-0">
        <legend className="sr-only">Choose an effect</legend>
        {effects.map((e) => {
          const on = e.id === currentId;
          return (
            <label
              key={e.id}
              className={`relative flex cursor-pointer items-center gap-3 px-4 py-1.5 has-[:focus-visible]:outline-2 has-[:focus-visible]:-outline-offset-2 has-[:focus-visible]:outline-lit ${
                on ? 'bg-raised text-lit' : 'text-muted hover:bg-raised/60 hover:text-text'
              }`}
            >
              <input type="radio" name="effect" className="sr-only" checked={on} onChange={() => onSelect(e.id)} />
              <Lamp state={on ? 'lit' : 'ring'} size={9} />
              <span className={on ? 'font-medium' : ''}>
                {e.name}
                {e.audio && (
                  <span role="img" aria-label="follows sound" title="Follows the sound playing on your computer" className="ml-1.5 text-muted">
                    ♪
                  </span>
                )}
              </span>
            </label>
          );
        })}
      </fieldset>
      {current && <p className="px-4 pt-2 text-meta text-muted">{current.description}</p>}
    </section>
  );
}
