import { useEffect, useState } from 'react';
import { Clock, RefreshCw } from 'lucide-react';
import { useStore } from '../store';
import { Badge, Button, EmptyState, ErrorBox, Field, Panel, inputClass } from '../components/ui';
import { cn } from '../lib/utils';

export function HistoryScreen() {
  const settings = useStore((s) => s.settings);
  const history = useStore((s) => s.history);
  const historyError = useStore((s) => s.historyError);
  const historyBusy = useStore((s) => s.historyBusy);
  const refreshHistory = useStore((s) => s.refreshHistory);
  const [dest, setDest] = useState(settings.dest);

  useEffect(() => {
    void refreshHistory(dest);
  }, [dest, refreshHistory]);

  return (
    <Panel
      title="History"
      tip="Saved jobs for the selected destination folder. Refresh reloads the list."
      actions={
        <Button
          variant="secondary"
          size="sm"
          onClick={() => void refreshHistory(dest)}
          disabled={historyBusy}
          title="Reload saved jobs for this folder."
        >
          <RefreshCw aria-hidden="true" className={cn(historyBusy && 'animate-spin')} />
          {historyBusy ? 'Loading…' : 'Refresh'}
        </Button>
      }
    >
      <div className="mb-3 max-w-md">
        <Field
          label="Destination folder"
          tip="Folder that holds saved jobs. Change it to view another folder."
        >
          <input className={inputClass} value={dest} onChange={(e) => setDest(e.target.value)} />
        </Field>
      </div>
      <div className="mb-3 empty:hidden">
        <ErrorBox error={historyError} />
      </div>
      {history.length === 0 ? (
        <EmptyState icon={<Clock aria-hidden="true" />}>No saved jobs in this folder.</EmptyState>
      ) : (
        <div className="overflow-auto rounded-2xl bg-muted/30 ring-1 ring-inset ring-border/60">
          <table className="w-full caption-bottom text-left text-sm">
            <thead className="border-b border-border/70">
              <tr>
                <th className="h-10 px-3 text-left align-middle text-xs font-medium whitespace-nowrap text-muted-foreground">Job</th>
                <th className="h-10 px-3 text-left align-middle text-xs font-medium whitespace-nowrap text-muted-foreground">State</th>
                <th className="h-10 px-3 text-left align-middle text-xs font-medium whitespace-nowrap text-muted-foreground">Source</th>
                <th className="h-10 px-3 text-left align-middle text-xs font-medium whitespace-nowrap text-muted-foreground">Quality</th>
                <th className="h-10 px-3 text-left align-middle text-xs font-medium whitespace-nowrap text-muted-foreground">Output</th>
                <th className="h-10 px-3 text-left align-middle text-xs font-medium whitespace-nowrap text-muted-foreground">Mode</th>
                <th className="h-10 px-3 text-left align-middle text-xs font-medium whitespace-nowrap text-muted-foreground">Error</th>
              </tr>
            </thead>
            <tbody>
              {history.map((job) => (
                <tr
                  key={job.job_id}
                  className="border-b border-border/50 align-middle transition-colors last:border-0 hover:bg-muted/40"
                >
                  <td className="px-3 py-2.5 font-mono text-xs whitespace-nowrap text-foreground/85">{job.job_id}</td>
                  <td className="px-3 py-2.5">
                    <Badge
                      text={job.state}
                      tone={
                        job.state === 'completed'
                          ? 'green'
                          : job.state === 'failed' || job.state === 'cancelled'
                            ? 'red'
                            : 'blue'
                      }
                    />
                  </td>
                  <td className="max-w-xs truncate px-3 py-2.5 text-foreground/90" title={job.source_identity}>
                    {job.source_identity}
                  </td>
                  <td className="px-3 py-2.5 whitespace-nowrap text-muted-foreground">{job.quality}</td>
                  <td className="px-3 py-2.5 whitespace-nowrap text-muted-foreground">{job.output}</td>
                  <td className="px-3 py-2.5 whitespace-nowrap text-muted-foreground">{job.mode}</td>
                  <td
                    className="max-w-xs truncate px-3 py-2.5 text-xs text-destructive"
                    title={job.error_message ?? undefined}
                  >
                    {job.error_message ?? ''}
                  </td>
                </tr>
              ))}
            </tbody>
          </table>
        </div>
      )}
    </Panel>
  );
}
