import { Fragment, useId } from 'react';
import { ScopePermission, type ApiKeyScopes } from '@/api/types/apiKey';
import { Checkbox } from '@/ui';
import { PERMISSIONS, RESOURCES, SCOPE_NOTES, toggleScope } from '../lib/apiKeyModel';
import styles from './Settings.module.css';

interface Props {
  value: ApiKeyScopes;
  onChange: (next: ApiKeyScopes) => void;
  error?: string;
}

const PERMISSION_LABEL: Record<ScopePermission, string> = {
  [ScopePermission.Read]: 'Read',
  [ScopePermission.Write]: 'Write',
};

/** Read and write per resource, each saying what it covers. Write does not include read. */
export function ScopeGrid({ value, onChange, error }: Props) {
  const id = useId();
  return (
    <div className={styles.form}>
      <p className={styles.scopeLead}>
        Write does not include read. To let a key do both, select both.
      </p>
      <table className={styles.scopes}>
        <caption className="sr-only">Permissions for this key</caption>
        <thead>
          <tr>
            <th scope="col">Resource</th>
            {PERMISSIONS.map((p) => (
              <th key={p} scope="col" className={styles.check}>
                {PERMISSION_LABEL[p]}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {RESOURCES.map((r) => (
            <Fragment key={r.key}>
              <tr>
                <th scope="row">{r.label}</th>
                {PERMISSIONS.map((p) => (
                  <td key={p} className={styles.check}>
                    <Checkbox
                      aria-label={`${r.label} ${p}`}
                      aria-describedby={`${id}-${r.key}-${p}`}
                      checked={value[r.key].includes(p)}
                      onCheckedChange={(on) => onChange(toggleScope(value, r.key, p, on))}
                    />
                  </td>
                ))}
              </tr>
              <tr>
                <td colSpan={3}>
                  <dl className={styles.covers}>
                    {PERMISSIONS.map((p) => (
                      <div key={p}>
                        <dt>{PERMISSION_LABEL[p]}</dt>
                        <dd id={`${id}-${r.key}-${p}`}>{r.covers[p]}</dd>
                      </div>
                    ))}
                  </dl>
                </td>
              </tr>
            </Fragment>
          ))}
        </tbody>
      </table>
      <ul className={styles.scopeNotes}>
        {SCOPE_NOTES.map((note) => (
          <li key={note}>{note}</li>
        ))}
      </ul>
      {error ? (
        <p className={styles.fieldError} role="alert">
          {error}
        </p>
      ) : null}
    </div>
  );
}
