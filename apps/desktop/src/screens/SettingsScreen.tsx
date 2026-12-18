import { RefreshCw } from 'lucide-react';
import { useStore } from '../store';
import { Button, CheckboxRow, Field, NativeSelect, Notice, Panel, inputClass } from '../components/ui';

const QUALITY_TIP =
  'Default video quality for new downloads. best picks the highest resolution. 720p and 1080p request that height.';

const OUTPUT_TIP =
  'Default output layout. Separate files creates one MP4 for each range. Merged file joins all ranges into one MP4 in the order shown.';

const MODE_TIP =
  'Default trim mode. Accurate cuts at the exact start and end times. Fast copies from the nearest keyframe and can include extra footage.';

const ENCODER_TIP =
  'Default encoder for accurate trimming. Auto uses NVIDIA NVENC when available, then falls back to CPU. CPU always works. NVENC needs a supported NVIDIA GPU.';

export function SettingsScreen() {
  const settings = useStore((s) => s.settings);
  const updateSettings = useStore((s) => s.updateSettings);
  const cli = useStore((s) => s.cli);
  const loadCliInfo = useStore((s) => s.loadCliInfo);

  return (
    <div className="space-y-4">
      <Panel
        title="Defaults"
        tip="Defaults for new Source requests. Changes do not affect jobs already in the queue."
      >
        <div className="grid gap-3 md:grid-cols-2">
          <Field
            label="Default destination folder"
            tip="Folder for new exports and job data. Existing files are never overwritten."
          >
            <input
              className={inputClass}
              value={settings.dest}
              onChange={(e) => updateSettings({ dest: e.target.value })}
            />
          </Field>
          <Field label="Default quality" tip={QUALITY_TIP}>
            <NativeSelect
              value={settings.defaultQuality}
              onChange={(e) => updateSettings({ defaultQuality: e.target.value })}
            >
              <option value="best">best</option>
              <option value="worst">worst</option>
              <option value="720p">720p</option>
              <option value="1080p">1080p</option>
            </NativeSelect>
          </Field>
          <Field label="Default output" tip={OUTPUT_TIP}>
            <NativeSelect
              value={settings.defaultOutput}
              onChange={(e) => updateSettings({ defaultOutput: e.target.value as typeof settings.defaultOutput })}
            >
              <option value="separate">Separate files</option>
              <option value="merged">Merged file</option>
            </NativeSelect>
          </Field>
          <Field label="Default trim mode" tip={MODE_TIP}>
            <NativeSelect
              value={settings.defaultMode}
              onChange={(e) => updateSettings({ defaultMode: e.target.value as typeof settings.defaultMode })}
            >
              <option value="accurate">accurate</option>
              <option value="fast">fast</option>
            </NativeSelect>
          </Field>
          <Field label="Default encoder" tip={ENCODER_TIP}>
            <NativeSelect
              value={settings.defaultEncoder}
              onChange={(e) => updateSettings({ defaultEncoder: e.target.value as typeof settings.defaultEncoder })}
            >
              <option value="auto">auto</option>
              <option value="cpu">cpu</option>
              <option value="nvenc">nvenc</option>
            </NativeSelect>
          </Field>
        </div>
      </Panel>

      <Panel
        title="Local testing"
        tip="Options for local test sources and the test server. Turn them off for normal Kick use."
      >
        <div className="space-y-3.5">
          <CheckboxRow
            checked={settings.fixture}
            onChange={(checked) => updateSettings({ fixture: checked })}
            label="Enable local test sources"
            tip="Allow test sources such as fixture-vod-4h and local HTTP test URLs."
          />
          <Field
            label="Test server address"
            tip="Address of the local test server. Default: http://127.0.0.1:8787."
          >
            <input
              className={inputClass}
              value={settings.fixtureBase}
              onChange={(e) => updateSettings({ fixtureBase: e.target.value })}
            />
          </Field>
          <CheckboxRow
            checked={settings.allowLoopback}
            onChange={(checked) => updateSettings({ allowLoopback: checked })}
            label="Allow local HTTP URLs for testing"
            tip="Allow http://127.0.0.1 and localhost URLs even without a test source name. Keep this off for normal use."
          />
          <Notice tone="muted" className="text-xs">
            Turn these off for normal use. Remote links must then use HTTPS.
          </Notice>
        </div>
      </Panel>

      <Panel
        title="Engine and tools"
        tipPlacement="top"
        tip="Kick Downloader uses the kickdl engine to plan and download, and FFmpeg/FFprobe to export MP4 files. The portable folder includes FFmpeg and FFprobe next to kickdl.exe. You can also set KICKDL_FFMPEG and KICKDL_FFPROBE."
        actions={
          <Button
            variant="secondary"
            size="sm"
            onClick={() => void loadCliInfo()}
            title="Check that the app can find the kickdl engine."
          >
            <RefreshCw aria-hidden="true" />
            Check engine
          </Button>
        }
      >
        <p className="text-sm leading-relaxed text-muted-foreground">
          The app uses the kickdl engine and the included FFmpeg/FFprobe to download and export MP4 files.
        </p>
        {cli ? (
          <div className="mt-3 rounded-2xl bg-muted/40 px-4 py-3 font-mono text-xs text-foreground/80 ring-1 ring-inset ring-border/60">
            <div title="Engine file path. Set KICKDL_CLI to change it.">
              Engine: {cli.path}
            </div>
            <div className={cli.exists ? 'mt-1 text-primary' : 'mt-1 text-destructive'}>
              {cli.exists ? 'Engine found.' : 'Engine not found. Build the workspace CLI or set KICKDL_CLI.'}
            </div>
          </div>
        ) : null}
      </Panel>
    </div>
  );
}
