import { CircleAlert } from 'lucide-react';

import { Alert, AlertDescription, AlertTitle } from '@/components/ui/alert';
import {
  AlertDialog, AlertDialogCancel, AlertDialogContent, AlertDialogDescription,
  AlertDialogFooter, AlertDialogHeader, AlertDialogTitle,
} from '@/components/ui/alert-dialog';
import { Button } from '@/components/ui/button';
import { Spinner } from '@/components/kit';

// What one connection would run, as the server groups it.
export type CreateGroup = { dataSource: string; statements: string[]; notes?: string[] };

// `always` keeps the box when nothing is left to run (after a failed run).
function Statements({
  statements, notes, always = false,
}: { statements: string[]; notes?: string[]; always?: boolean }) {
  return (
    <>
      {statements.length || always ? (
        <pre
          data-slot="model-create-statements"
          className="tw:m-0 tw:max-h-80 tw:overflow-auto tw:rounded-md tw:border tw:bg-muted tw:p-3 tw:text-xs tw:whitespace-pre-wrap"
        >
          {statements.map((s) => `${s};`).join('\n\n')}
        </pre>
      ) : null}
      {notes?.length ? (
        <Alert data-slot="model-create-notes">
          <CircleAlert />
          <AlertTitle>Left out by this database</AlertTitle>
          <AlertDescription>
            <ul className="tw:m-0 tw:list-disc tw:pl-4">
              {notes.map((n) => <li key={n}>{n}</li>)}
            </ul>
          </AlertDescription>
        </Alert>
      ) : null}
    </>
  );
}

// The CREATE TABLE statements the server would run, asked before running
// them: one section per connection when the server groups them (by
// connection name, in its order). An error of the run stays on it.
export function CreateTablesDialog({
  open, dataSource, statements, notes, groups, error, created, running, onCreate, onClose,
}: {
  open: boolean;
  dataSource: string;
  statements: string[];
  // What the database leaves out (no foreign keys, no UNIQUE…).
  notes?: string[];
  // The statements and notes of each connection; `statements` and `notes`
  // are only the model's own connection's then.
  groups?: CreateGroup[];
  error?: string | null;
  // Tables a run already created before it failed.
  created?: string[];
  running: boolean;
  onCreate(): void;
  onClose(): void;
}) {
  const shown = (groups ?? []).filter((g) => g.statements.length || g.notes?.length);
  const names = shown.length ? shown.map((g) => g.dataSource) : [dataSource];
  return (
    <AlertDialog open={open} onOpenChange={(next) => !next && !running && onClose()}>
      <AlertDialogContent className="tw:sm:max-w-2xl">
        <AlertDialogHeader>
          <AlertDialogTitle>Create the new tables?</AlertDialogTitle>
          <AlertDialogDescription>{`This changes the database of ${names.join(', ')}`}</AlertDialogDescription>
        </AlertDialogHeader>
        {shown.length ? (
          <div className="tw:flex tw:max-h-[60vh] tw:flex-col tw:gap-3 tw:overflow-auto">
            {shown.map((g) => (
              <section key={g.dataSource} data-slot="model-create-group" className="tw:flex tw:flex-col tw:gap-2">
                <h3 className="tw:m-0 tw:text-sm tw:font-semibold">{`Connection ${g.dataSource}`}</h3>
                <Statements statements={g.statements} notes={g.notes} />
              </section>
            ))}
          </div>
        ) : (
          <Statements statements={statements} notes={notes} always />
        )}
        {created?.length ? (
          <p data-slot="model-create-created" className="tw:m-0 tw:text-sm">
            {`Already created: ${created.join(', ')}`}
          </p>
        ) : null}
        {error ? (
          <Alert variant="destructive" data-slot="model-create-error">
            <CircleAlert />
            <AlertTitle>Could not create every table</AlertTitle>
            <AlertDescription>{error}</AlertDescription>
          </Alert>
        ) : null}
        <AlertDialogFooter>
          <AlertDialogCancel disabled={running}>Cancel</AlertDialogCancel>
          <Button type="button" disabled={running} onClick={onCreate}>
            {running ? <Spinner className="tw:text-current" /> : null}
            Create
          </Button>
        </AlertDialogFooter>
      </AlertDialogContent>
    </AlertDialog>
  );
}
