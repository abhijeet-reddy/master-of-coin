import { Combobox, Field, Input } from '@/ui';
import type { Person } from '@/api/types';
import type { useImportGroup } from '../hooks/useImportGroup';
import { importedWays, pickOptions, NEW_PERSON, type ImportRow } from '../lib/importModel';
import { waysLabel } from '../lib/splitGroupModel';
import { Warning } from './Notice';
import styles from './SplitGroups.module.css';

interface Props {
  form: ReturnType<typeof useImportGroup>;
  /** The provider's name. */
  provider: string;
}

/** The picked group's name, and who each of its members is here. */
export function ImportGroupMembers({ form: f, provider }: Props) {
  const people = f.peopleQ.data ?? [];
  return (
    <>
      <Field label="Name" required error={f.error.name}>
        <Input autoComplete="off" value={f.name} onChange={(e) => f.setName(e.target.value)} />
      </Field>
      <div>
        <h3 className={styles.subhead}>Who is who</h3>
        <p className={styles.hint}>
          Pick the person each {provider} member is here. You are always included, so this group
          splits <strong>{waysLabel(importedWays(f.rows))}</strong>.
        </p>
      </div>
      {f.rows.length > 0 ? (
        <ul className={`${styles.importRows} moc-stagger`}>
          {f.rows.map((row) => (
            <MemberRow
              key={row.member.external_user_id}
              row={row}
              options={pickOptions(row, f.rows, people)}
              onPick={(pick) => f.setPick(row.member.external_user_id, pick)}
              person={people.find((p) => p.id === row.pick)}
            />
          ))}
        </ul>
      ) : null}
    </>
  );
}

interface RowProps {
  row: ImportRow;
  options: ReturnType<typeof pickOptions>;
  onPick: (pick: string) => void;
  person?: Person;
}

function MemberRow({ row, options, onPick, person }: RowProps) {
  const { member, pick, guessed } = row;
  const noteId = `import-note-${member.external_user_id}`;
  return (
    <li className={styles.importRow}>
      <span className={styles.name}>{member.full_name}</span>
      <Combobox
        value={pick}
        onChange={(v) => onPick(v ?? NEW_PERSON)}
        options={options}
        searchPlaceholder="Search people"
        aria-label={`${member.full_name} is`}
        aria-describedby={guessed ? noteId : undefined}
      />
      {guessed && person ? (
        <div id={noteId} className={styles.importNote}>
          <Warning>Matched by name only. Check that {person.name} is the same person.</Warning>
        </div>
      ) : null}
    </li>
  );
}
