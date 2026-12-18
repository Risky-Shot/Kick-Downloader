import { useCallback, useEffect, useId, useMemo, useRef, useState } from 'react';
import Hls, { ErrorTypes, Events, type ErrorData } from 'hls.js';
import {
  ChevronDown,
  LoaderCircle,
  Maximize,
  Minimize,
  Pause,
  Play,
  Settings,
  Square,
  Volume2,
  VolumeX,
} from 'lucide-react';
import type { ApiError } from '../types';
import {
  clampSeekSeconds,
  pickPreviewLevel,
  type PreviewLevelInfo,
  type PreviewSeekRequest,
} from '../lib/preview';
import { cn } from '../lib/utils';
import { Button, ErrorBox } from './ui';

type Phase = 'idle' | 'loading' | 'ready';

const PREVIEW_SPEEDS = [0.5, 0.75, 1, 1.25, 1.5, 2] as const;

function previewErrorFromHls(data: ErrorData): ApiError {
  const status = data.response?.code;
  if (data.type === ErrorTypes.NETWORK_ERROR) {
    return {
      message:
        status && status > 0
          ? `Preview could not load the stream (HTTP ${status}).`
          : 'Preview could not load the stream.',
      recovery: 'Check your connection, then try again. Some sources block playback in the app.',
    };
  }
  if (data.type === ErrorTypes.MEDIA_ERROR) {
    return {
      message: 'The player could not decode this stream.',
      recovery: 'Try another quality or source.',
    };
  }
  return {
    message: 'Preview stopped because of a playback error.',
    recovery: 'Try again, or inspect the source again.',
  };
}

function normalizePreviewHeights(values: readonly number[] | undefined): number[] {
  const heights = new Set<number>();
  for (const value of values ?? []) {
    if (Number.isFinite(value) && value > 0) heights.add(Math.round(value));
  }
  return [...heights].sort((a, b) => b - a);
}

function defaultPreviewHeight(heights: number[]): number | null {
  if (heights.includes(720)) return 720;
  return heights[0] ?? null;
}

function formatPlayerTime(totalSeconds: number): string {
  const safe = Number.isFinite(totalSeconds) && totalSeconds > 0 ? totalSeconds : 0;
  const whole = Math.floor(safe);
  const h = Math.floor(whole / 3600);
  const m = Math.floor((whole % 3600) / 60);
  const s = whole % 60;
  return `${String(h).padStart(2, '0')}:${String(m).padStart(2, '0')}:${String(s).padStart(2, '0')}`;
}

export function PreviewPlayer({
  playlistUrl,
  seekRequest,
  qualities,
}: {
  playlistUrl: string;
  seekRequest?: PreviewSeekRequest | null;
  qualities?: number[];
}) {
  const variantHeights = useMemo(() => normalizePreviewHeights(qualities), [qualities]);
  const playerRef = useRef<HTMLDivElement | null>(null);
  const videoRef = useRef<HTMLVideoElement | null>(null);
  const hlsRef = useRef<Hls | null>(null);
  const activeRef = useRef(false);
  const pendingSeekRef = useRef<number | null>(null);
  const lastSeekTokenRef = useRef<number | null>(null);
  const qualityLabelId = useId();
  const speedId = useId();
  const [phase, setPhase] = useState<Phase>('idle');
  const [quality, setQuality] = useState<number | null>(() => defaultPreviewHeight(variantHeights));
  const [levels, setLevels] = useState<PreviewLevelInfo[]>([]);
  const [activeHeight, setActiveHeight] = useState<number | null>(null);
  const [error, setError] = useState<ApiError | null>(null);
  const [playing, setPlaying] = useState(false);
  const [currentTime, setCurrentTime] = useState(0);
  const [duration, setDuration] = useState(0);
  const [volume, setVolume] = useState(1);
  const [muted, setMuted] = useState(false);
  const [rate, setRate] = useState(1);
  const [fullscreen, setFullscreen] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);

  const levelHeights = useMemo(
    () => normalizePreviewHeights(levels.map((level) => level.height)),
    [levels],
  );
  const qualityOptions = variantHeights.length > 0 ? variantHeights : levelHeights;

  useEffect(() => {
    setQuality((prev) =>
      prev !== null && qualityOptions.includes(prev) ? prev : defaultPreviewHeight(qualityOptions),
    );
  }, [qualityOptions]);

  const destroyHls = useCallback(() => {
    const hls = hlsRef.current;
    if (hls) {
      hlsRef.current = null;
      hls.destroy();
    }
  }, []);

  const resetPlaybackState = useCallback((startAt = 0) => {
    setPlaying(false);
    setCurrentTime(startAt);
    setDuration(0);
    setSettingsOpen(false);
  }, []);

  const stopPreview = useCallback(() => {
    activeRef.current = false;
    pendingSeekRef.current = null;
    destroyHls();
    const video = videoRef.current;
    if (video) {
      video.pause();
      video.removeAttribute('src');
      video.load();
    }
    setPhase('idle');
    setLevels([]);
    setActiveHeight(null);
    setError(null);
    resetPlaybackState();
  }, [destroyHls, resetPlaybackState]);

  useEffect(() => {
    return () => {
      activeRef.current = false;
      destroyHls();
    };
  }, [destroyHls]);

  useEffect(() => {
    const onChange = () => setFullscreen(document.fullscreenElement === playerRef.current);
    document.addEventListener('fullscreenchange', onChange);
    return () => document.removeEventListener('fullscreenchange', onChange);
  }, []);

  const applyVideoSeek = useCallback((video: HTMLVideoElement, targetSeconds: number) => {
    const target = clampSeekSeconds(targetSeconds, video.duration);
    try {
      video.currentTime = target;
      setCurrentTime(target);
      pendingSeekRef.current = null;
    } catch {
      // The seek waits for metadata.
    }
  }, []);

  useEffect(() => {
    if (!seekRequest) return;
    const isNew = lastSeekTokenRef.current !== seekRequest.token;
    if (isNew) {
      lastSeekTokenRef.current = seekRequest.token;
      const target = Math.max(0, seekRequest.seconds);
      pendingSeekRef.current = target;
      const video = videoRef.current;
      if (video && phase === 'ready') applyVideoSeek(video, target);
      return;
    }
    if (phase === 'ready' && pendingSeekRef.current !== null) {
      const video = videoRef.current;
      if (video) applyVideoSeek(video, pendingSeekRef.current);
    }
  }, [applyVideoSeek, phase, seekRequest]);

  const failPreview = useCallback(
    (apiError: ApiError) => {
      activeRef.current = false;
      pendingSeekRef.current = null;
      destroyHls();
      const video = videoRef.current;
      if (video) {
        video.pause();
        video.removeAttribute('src');
        video.load();
      }
      setError(apiError);
      setPhase('idle');
      setLevels([]);
      setActiveHeight(null);
      resetPlaybackState();
    },
    [destroyHls, resetPlaybackState],
  );

  const startPreview = () => {
    const video = videoRef.current;
    if (!video || phase === 'loading') return;
    activeRef.current = true;
    destroyHls();
    setError(null);
    setLevels([]);
    setActiveHeight(null);
    setPhase('loading');
    resetPlaybackState(pendingSeekRef.current ?? 0);

    if (Hls.isSupported()) {
      const hls = new Hls({
        autoStartLoad: false,
        capLevelToPlayerSize: false,
        maxBufferLength: 30,
        backBufferLength: 30,
      });
      hlsRef.current = hls;
      hls.on(Events.MANIFEST_PARSED, () => {
        if (!activeRef.current) return;
        const nextLevels: PreviewLevelInfo[] = hls.levels.map((level, index) => ({
          index,
          height: level.height,
          bitrate: level.bitrate,
        }));
        setLevels(nextLevels);
        const nextHeights = normalizePreviewHeights(nextLevels.map((level) => level.height));
        const preferredQuality = quality ?? defaultPreviewHeight(nextHeights);
        const chosen =
          preferredQuality !== null
            ? pickPreviewLevel(nextLevels, preferredQuality)
            : (nextLevels[0] ?? null);
        if (chosen) {
          hls.startLevel = chosen.index;
          setActiveHeight(chosen.height);
        }
        const startAt = pendingSeekRef.current;
        hls.startLoad(startAt !== null && startAt > 0 ? startAt : -1);
        setPhase('ready');
        if (startAt !== null) applyVideoSeek(video, startAt);
        void video.play().catch(() => {
          // The custom controls stay ready if the app cannot auto-play.
        });
      });
      hls.on(Events.LEVEL_SWITCHED, (_event, data) => {
        if (!activeRef.current) return;
        const level = hls.levels[data.level];
        if (level && level.height > 0) setActiveHeight(level.height);
      });
      hls.on(Events.ERROR, (_event, data) => {
        if (!data.fatal || !activeRef.current) return;
        failPreview(previewErrorFromHls(data));
      });
      hls.loadSource(playlistUrl);
      hls.attachMedia(video);
      return;
    }

    if (video.canPlayType('application/vnd.apple.mpegurl')) {
      const onReady = () => {
        if (!activeRef.current) return;
        setPhase('ready');
        if (pendingSeekRef.current !== null) applyVideoSeek(video, pendingSeekRef.current);
        void video.play().catch(() => {});
      };
      const onError = () => {
        if (!activeRef.current) return;
        failPreview({
          message: 'Preview could not load the stream.',
          recovery: 'Check your connection, then try again.',
        });
      };
      video.addEventListener('loadedmetadata', onReady, { once: true });
      video.addEventListener('error', onError, { once: true });
      video.src = playlistUrl;
      video.load();
      return;
    }

    failPreview({
      message: 'HLS preview is not supported on this computer.',
      recovery: 'Use another media player to watch this stream.',
    });
  };

  const togglePlayback = () => {
    const video = videoRef.current;
    if (!video) return;
    if (phase === 'idle') {
      startPreview();
      return;
    }
    if (phase === 'loading') return;
    if (video.paused || video.ended) {
      if (video.ended) video.currentTime = 0;
      void video.play().catch(() => {});
    } else {
      video.pause();
    }
  };

  const syncTime = () => {
    const video = videoRef.current;
    if (video) setCurrentTime(video.currentTime || 0);
  };

  const syncDuration = () => {
    const video = videoRef.current;
    if (!video) return;
    setDuration(Number.isFinite(video.duration) ? video.duration : 0);
    if (pendingSeekRef.current !== null) applyVideoSeek(video, pendingSeekRef.current);
  };

  const syncVolume = () => {
    const video = videoRef.current;
    if (!video) return;
    setVolume(video.volume);
    setMuted(video.muted);
  };

  const seekTo = (next: number) => {
    const video = videoRef.current;
    if (!video) return;
    video.currentTime = next;
    setCurrentTime(next);
  };

  const setVolumeValue = (next: number) => {
    const video = videoRef.current;
    if (!video) return;
    video.volume = next;
    if (next === 0) video.muted = true;
    else if (video.muted) video.muted = false;
    setVolume(next);
    setMuted(video.muted);
  };

  const toggleMute = () => {
    const video = videoRef.current;
    if (!video) return;
    if (video.muted || video.volume === 0) {
      video.muted = false;
      if (video.volume === 0) video.volume = 0.5;
      setVolume(video.volume);
      setMuted(false);
    } else {
      video.muted = true;
      setMuted(true);
    }
  };

  const changeRate = (next: number) => {
    const video = videoRef.current;
    if (video) video.playbackRate = next;
    setRate(next);
  };

  const toggleFullscreen = () => {
    const player = playerRef.current;
    if (!player) return;
    if (document.fullscreenElement === player) {
      void document.exitFullscreen().catch(() => {});
    } else {
      void player.requestFullscreen?.().catch(() => {});
    }
  };

  const chooseQuality = (option: number) => {
    setQuality(option);
    const hls = hlsRef.current;
    if (phase !== 'ready' || !hls) return;
    const chosen = pickPreviewLevel(levels, option);
    if (!chosen) return;
    const video = videoRef.current;
    const wasPlaying = video ? !video.paused : false;
    if (wasPlaying) {
      if (hls.nextLevel !== chosen.index) hls.nextLevel = chosen.index;
      if (video) void video.play().catch(() => {});
    } else if (hls.currentLevel !== chosen.index) {
      hls.currentLevel = chosen.index;
    }
    setActiveHeight(chosen.height);
  };

  const qualityMismatch = activeHeight !== null && quality !== null && activeHeight !== quality;
  const volumeValue = muted ? 0 : volume;

  return (
    <div className="flex min-h-0 flex-1 flex-col gap-2">
      <div
        ref={playerRef}
        className={cn(
          'flex min-h-0 flex-1 flex-col overflow-hidden bg-black ring-1 ring-foreground/10',
          fullscreen ? 'h-full w-full rounded-none' : 'rounded-2xl',
        )}
      >
        <div className="relative min-h-0 flex-1 bg-black">
          <video
            ref={videoRef}
            playsInline
            className={cn(
              'absolute inset-0 h-full w-full object-contain',
              phase === 'ready' && 'cursor-pointer',
            )}
            aria-label="VOD preview"
            onClick={togglePlayback}
            onTimeUpdate={syncTime}
            onSeeked={syncTime}
            onDurationChange={syncDuration}
            onLoadedMetadata={syncDuration}
            onPlay={() => setPlaying(true)}
            onPause={() => setPlaying(false)}
            onEnded={() => setPlaying(false)}
            onVolumeChange={syncVolume}
            onRateChange={() => {
              const video = videoRef.current;
              if (video) setRate(video.playbackRate);
            }}
          />
          {phase !== 'ready' ? (
            <div className="absolute inset-0 flex items-center justify-center bg-black/60 px-5 text-center">
              {phase === 'loading' ? (
                <div className="flex flex-col items-center gap-2">
                  <LoaderCircle aria-hidden="true" className="size-6 animate-spin text-primary" />
                  <p className="text-sm text-foreground">Loading preview…</p>
                </div>
              ) : (
                <Button
                  onClick={startPreview}
                  title="Start the preview. Video streams only while you watch."
                >
                  <Play aria-hidden="true" />
                  {error ? 'Try again' : 'Play preview'}
                </Button>
              )}
            </div>
          ) : null}
        </div>

        <div className="shrink-0 border-t border-border/70 bg-card px-3 py-2">
          <input
            type="range"
            aria-label="Seek"
            min={0}
            max={duration || 0}
            step={0.1}
            value={duration > 0 ? Math.min(currentTime, duration) : 0}
            disabled={phase !== 'ready' || duration <= 0}
            onChange={(event) => seekTo(Number(event.target.value))}
            title="Seek through the preview."
            className="player-range block w-full"
          />
          <div className="mt-1.5 flex flex-wrap items-center gap-2">
            <div className="flex items-center gap-1">
              <Button
                size="icon-sm"
                variant="secondary"
                onClick={togglePlayback}
                disabled={phase === 'loading'}
                aria-label={playing ? 'Pause preview' : 'Play preview'}
                title={
                  phase === 'idle'
                    ? 'Start the preview.'
                    : playing
                      ? 'Pause the preview.'
                      : 'Play the preview.'
                }
              >
                {playing ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
              </Button>
              {phase !== 'idle' ? (
                <Button
                  size="icon-sm"
                  variant="ghost"
                  onClick={stopPreview}
                  aria-label="Stop preview"
                  title="Stop the preview."
                >
                  <Square aria-hidden="true" />
                </Button>
              ) : null}
              <Button
                size="icon-sm"
                variant="ghost"
                onClick={toggleMute}
                disabled={phase !== 'ready'}
                aria-label={volumeValue === 0 ? 'Unmute preview' : 'Mute preview'}
                title={volumeValue === 0 ? 'Unmute.' : 'Mute.'}
              >
                {volumeValue === 0 ? <VolumeX aria-hidden="true" /> : <Volume2 aria-hidden="true" />}
              </Button>
              <input
                type="range"
                aria-label="Volume"
                min={0}
                max={1}
                step={0.05}
                value={volumeValue}
                disabled={phase !== 'ready'}
                onChange={(event) => setVolumeValue(Number(event.target.value))}
                title="Volume"
                className="player-range w-20"
              />
            </div>

            <span className="mx-auto min-w-0 font-mono text-xs tabular-nums text-muted-foreground">
              [{formatPlayerTime(currentTime)} / {formatPlayerTime(duration)}]
            </span>

            <div className="flex items-center gap-1">
              <div className="relative">
                <label htmlFor={speedId} className="sr-only">
                  Playback speed
                </label>
                <select
                  id={speedId}
                  value={rate}
                  disabled={phase !== 'ready'}
                  onChange={(event) => changeRate(Number(event.target.value))}
                  title="Playback speed"
                  className="h-7 cursor-pointer appearance-none rounded-xl border border-transparent bg-input/50 pr-6 pl-2.5 text-xs text-foreground outline-none transition-colors hover:bg-input/70 focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/30 disabled:cursor-not-allowed disabled:opacity-45"
                >
                  {PREVIEW_SPEEDS.map((value) => (
                    <option key={value} value={value}>
                      {value}x
                    </option>
                  ))}
                </select>
                <ChevronDown
                  aria-hidden="true"
                  className="pointer-events-none absolute top-1/2 right-1.5 size-3.5 -translate-y-1/2 text-muted-foreground"
                />
              </div>

              {qualityOptions.length > 0 ? (
                <div className="relative">
                  <Button
                    size="icon-sm"
                    variant="ghost"
                    onClick={() => setSettingsOpen((open) => !open)}
                    aria-label="Preview settings"
                    aria-haspopup="dialog"
                    aria-expanded={settingsOpen}
                    title={quality !== null ? `Preview quality: ${quality}p.` : 'Preview quality'}
                  >
                    <Settings aria-hidden="true" />
                  </Button>
                  {settingsOpen ? (
                    <div
                      role="dialog"
                      aria-label="Preview settings"
                      className="absolute right-0 bottom-full z-30 mb-2 w-52 rounded-2xl bg-popover p-3 shadow-lg ring-1 ring-foreground/10"
                    >
                      <span
                        id={qualityLabelId}
                        className="text-xs font-medium text-popover-foreground"
                      >
                        Preview quality
                      </span>
                      <div
                        role="radiogroup"
                        aria-labelledby={qualityLabelId}
                        className="mt-2 flex flex-wrap items-center gap-0.5 rounded-2xl bg-muted/45 p-[3px] ring-1 ring-inset ring-border/60"
                      >
                        {qualityOptions.map((option) => (
                          <button
                            key={option}
                            type="button"
                            role="radio"
                            aria-checked={quality === option}
                            title={`Preview at ${option}p.`}
                            onClick={() => {
                              chooseQuality(option);
                              setSettingsOpen(false);
                            }}
                            className={cn(
                              'inline-flex h-6 items-center rounded-xl px-3 text-xs font-medium outline-none transition-colors focus-visible:ring-[3px] focus-visible:ring-ring/30',
                              quality === option
                                ? 'bg-primary text-primary-foreground shadow-sm'
                                : 'text-muted-foreground hover:bg-muted/70 hover:text-foreground',
                            )}
                          >
                            {option}p
                          </button>
                        ))}
                      </div>
                      {qualityMismatch ? (
                        <p className="mt-2 text-[0.6875rem] leading-relaxed text-amber-300">
                          Source has no {quality}p stream. Playing {activeHeight}p.
                        </p>
                      ) : null}
                    </div>
                  ) : null}
                </div>
              ) : null}

              <Button
                size="icon-sm"
                variant="ghost"
                onClick={toggleFullscreen}
                aria-label={fullscreen ? 'Exit fullscreen' : 'Fullscreen'}
                title={fullscreen ? 'Exit fullscreen.' : 'Fullscreen.'}
              >
                {fullscreen ? <Minimize aria-hidden="true" /> : <Maximize aria-hidden="true" />}
              </Button>
            </div>
          </div>
        </div>
      </div>

      {error ? <ErrorBox error={error} /> : null}
    </div>
  );
}
