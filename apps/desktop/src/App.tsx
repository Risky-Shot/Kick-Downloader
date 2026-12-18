import { useEffect, useState } from 'react';
import { onFinished, onProgress } from './api';
import { InfoTip } from './components/ui';
import { cn } from './lib/utils';
import { useStore, type Tab } from './store';
import { SourceScreen } from './screens/SourceScreen';
import { QueueScreen } from './screens/QueueScreen';
import { HistoryScreen } from './screens/HistoryScreen';
import { SettingsScreen } from './screens/SettingsScreen';

const TABS: Array<{ id: Tab; label: string; tip: string }> = [
  {
    id: 'source',
    label: 'Source',
    tip: 'Paste a Kick VOD link and choose the time ranges to save.',
  },
  {
    id: 'queue',
    label: 'Queue',
    tip: 'Track downloads and control jobs.',
  },
  {
    id: 'history',
    label: 'History',
    tip: 'Saved jobs for the selected destination folder.',
  },
  {
    id: 'settings',
    label: 'Settings',
    tip: 'Defaults, local test options and engine status.',
  },
];

const SPLASH_DURATION_MS = 1800;

export default function App() {
  const [showSplash, setShowSplash] = useState(true);
  const tab = useStore((s) => s.tab);
  const setTab = useStore((s) => s.setTab);
  const rehydrate = useStore((s) => s.rehydrate);
  const handleProgress = useStore((s) => s.handleProgress);
  const handleFinished = useStore((s) => s.handleFinished);
  const loadCliInfo = useStore((s) => s.loadCliInfo);
  const jobCount = useStore((s) => s.jobOrder.length);

  useEffect(() => {
    const timer = window.setTimeout(() => setShowSplash(false), SPLASH_DURATION_MS);
    return () => window.clearTimeout(timer);
  }, []);

  useEffect(() => {
    const offProgress = onProgress(handleProgress);
    const offFinished = onFinished(handleFinished);
    void loadCliInfo();
    void rehydrate();
    return () => {
      offProgress();
      offFinished();
    };
  }, [handleProgress, handleFinished, loadCliInfo, rehydrate]);

  return (
    <div className="flex h-full min-h-0 w-full flex-col overflow-hidden bg-background text-foreground">
      {showSplash ? (
        <div
          role="status"
          aria-label="Kick Downloader is loading"
          className="fixed inset-0 z-[100] flex flex-col items-center justify-center gap-5 bg-background"
        >
          <img
            src="/logo.png"
            alt="Kick Downloader logo"
            className="splash-logo size-36 rounded-3xl object-contain"
          />
          <div className="text-lg font-semibold tracking-tight text-foreground">Kick Downloader</div>
        </div>
      ) : null}
      <header className="shrink-0 px-3 pt-2">
        <div className="w-full">
          <div className="flex w-full items-center justify-between gap-4 px-1 py-1">
            <div className="flex min-w-0 items-center gap-3">
              <img
                src="/logo.png"
                alt="Kick Downloader logo"
                className="size-10 shrink-0 rounded-2xl object-contain ring-1 ring-foreground/10"
              />
              <div className="min-w-0">
                <div className="flex items-center gap-1.5">
                  <h1 className="truncate text-[0.9375rem] font-semibold tracking-tight text-foreground">Kick Downloader</h1>
                  <InfoTip
                    label="Kick Downloader"
                    text={
                      'Download selected parts of public Kick VODs as MP4 files. Processing runs on this computer.'
                    }
                  />
                </div>
                <p className="text-xs text-muted-foreground">Save parts of Kick VODs as MP4 files</p>
              </div>
            </div>
            <nav
              className="flex h-8 shrink-0 items-center gap-0.5 overflow-x-auto rounded-2xl bg-muted/35 p-[3px] ring-1 ring-inset ring-border/60"
              role="tablist"
              aria-label="Main sections"
            >
              {TABS.map((item) => (
                <button
                  key={item.id}
                  role="tab"
                  aria-selected={tab === item.id}
                  title={item.tip}
                  className={cn(
                    'inline-flex h-full shrink-0 items-center gap-1.5 rounded-xl px-3.5 text-sm font-medium outline-none transition-colors focus-visible:ring-[3px] focus-visible:ring-ring/30',
                    tab === item.id
                      ? 'bg-primary text-primary-foreground shadow-sm'
                      : 'text-muted-foreground hover:bg-muted/70 hover:text-foreground',
                  )}
                  onClick={() => setTab(item.id)}
                >
                  {item.label}
                  {item.id === 'queue' && jobCount > 0 ? (
                    <span
                      className={cn(
                        'inline-flex h-4 min-w-4 items-center justify-center rounded-full px-1 text-[0.625rem] leading-none font-semibold',
                        tab === item.id ? 'bg-primary-foreground/15' : 'bg-muted text-foreground/80',
                      )}
                    >
                      {jobCount}
                    </span>
                  ) : null}
                </button>
              ))}
            </nav>
          </div>
        </div>
      </header>
      <main className="flex min-h-0 w-full flex-1 flex-col overflow-hidden px-3 pt-2 pb-3">
        {tab === 'source' ? <SourceScreen /> : null}
        {tab !== 'source' ? (
          <div className="min-h-0 flex-1 overflow-y-auto pr-1">
            {tab === 'queue' ? <QueueScreen /> : null}
            {tab === 'history' ? <HistoryScreen /> : null}
            {tab === 'settings' ? <SettingsScreen /> : null}
          </div>
        ) : null}
      </main>
    </div>
  );
}
