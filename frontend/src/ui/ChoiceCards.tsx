import { useId, type ReactNode } from 'react';
import styles from './ChoiceCards.module.css';

export interface Choice<V extends string> {
  value: V;
  label: ReactNode;
  hint?: ReactNode;
}

export interface ChoiceCardsProps<V extends string> {
  /** The question, shown above the cards. */
  label: ReactNode;
  value: V | null;
  options: ReadonlyArray<Choice<V>>;
  onChange: (value: V) => void;
}

/** One answer out of a few that need explaining. The whole card is the target. */
export function ChoiceCards<V extends string>({
  label,
  value,
  options,
  onChange,
}: ChoiceCardsProps<V>) {
  const name = useId();
  return (
    <fieldset className={styles.choices}>
      <legend>{label}</legend>
      <div>
        {options.map((o) => (
          <label key={o.value}>
            <input
              type="radio"
              name={name}
              checked={value === o.value}
              onChange={() => onChange(o.value)}
            />
            <span>
              {o.label}
              {o.hint ? <small>{o.hint}</small> : null}
            </span>
          </label>
        ))}
      </div>
    </fieldset>
  );
}
