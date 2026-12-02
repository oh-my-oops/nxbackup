import { useCallback, useEffect, useRef, useState } from "react";
import {
  api,
  onDisconnect,
  onEvent,
  type DaemonStatus,
  type NxEvent,
  type Progress,
} from "./api";
import { useI18n, type Lang } from "./i18n";
import { Overview } from "./components/Overview";
import { Settings } from "./components/Settings";
import { SnapshotBrowser } from "./components/SnapshotBrowser";
import "./App.css";

type Tab = "overview" | "snapshots" | "settings";

const TABS: { id: Tab; key: string }[] = [
  { id: "overview", key: "nav.overview" },
  { id: "snapshots", key: "nav.snapshots" },
  { id: "settings", key: "nav.settings" },
];

/// Keep just enough log history to look up why something failed, without
/// growing without bound during a backup that runs for hours.
const MAX_LOGS = 300;

export interface LogLine {
  level: string;
  line: string;
  at: string;
}

export default function App() {
  const { t, lang, setLang } = useI18n();
  const [tab, setTab] = useState<Tab>("overview");
  const [status, setStatus] = useState<DaemonStatus | null>(null);
  const [connected, setConnected] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [logs, setLogs] = useState<LogLine[]>([]);
  const [liveProgress, setLiveProgress] = useState<Progress | null>(null);
  const [showLogs, setShowLogs] = useState(false);
  /// Bumped whenever a job ends, to tell child tabs to reload their data.
  const [dataVersion, setDataVersion] = useState(0);

  const refreshStatus = useCallback(async () => {
    try {
      const next = await api.getStatus();
      setStatus(next);
      setConnected(true);
      setError(null);
      if (!next.current_job) setLiveProgress(null);
    } catch (e) {
      setConnected(false);
      setError(String(e));
    }
  }, []);

  useEffect(() => {
    refreshStatus();
    // Events carry progress; polling only catches changes made outside the GUI
    // (the timer running a backup, the config edited by hand), so it can be slow.
    const timer = setInterval(refreshStatus, 5000);
    return () => clearInterval(timer);
  }, [refreshStatus]);

  useEffect(() => {
    const clock = () =>
      new Date().toLocaleTimeString(lang === "vi" ? "vi-VN" : "en-US");
    const unlisten = onEvent((event: NxEvent) => {
      switch (event.type) {
        case "progress":
          setLiveProgress(event.progress);
          break;
        case "log":
          setLogs((previous) =>
            [
              ...previous,
              { level: event.level, line: event.line, at: clock() },
            ].slice(-MAX_LOGS),
          );
          if (event.level === "error") setShowLogs(true);
          break;
        case "job_started":
          setLogs((previous) =>
            [
              ...previous,
              {
                level: "info",
                line: t("job.started", { name: t(`job.${event.kind}`) }),
                at: clock(),
              },
            ].slice(-MAX_LOGS),
          );
          refreshStatus();
          break;
        case "job_finished":
          setLiveProgress(null);
          setDataVersion((version) => version + 1);
          refreshStatus();
          break;
        case "config_changed":
          setDataVersion((version) => version + 1);
          break;
      }
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [refreshStatus, t, lang]);

  // The tray menu is built in Rust, so it cannot read the dictionaries. Push
  // the strings over on mount and again whenever the language changes.
  useEffect(() => {
    api
      .setTrayLabels({
        open: t("tray.open"),
        backup: t("tray.backup"),
        cancel: t("tray.cancel"),
        quit: t("tray.quit"),
        loading: t("tray.loading"),
        never: t("tray.never"),
        running: t("tray.running"),
        runningPercent: t("tray.runningPercent"),
        success: t("tray.success"),
        cancelled: t("tray.cancelled"),
        failed: t("tray.failed"),
        timeFormat: t("tray.timeFormat"),
        jobBackup: t("job.backup"),
        jobRestore: t("job.restore"),
        jobCheck: t("job.check"),
        jobPrune: t("job.prune"),
        jobInitRepo: t("job.init_repo"),
      })
      .catch(() => {
        // No tray on this desktop, or it failed to register. Not worth an
        // error banner — the window itself still works.
      });
  }, [t, lang]);

  useEffect(() => {
    const unlisten = onDisconnect(() => {
      setConnected(false);
      setError(t("banner.disconnected"));
    });
    return () => {
      unlisten.then((fn) => fn());
    };
  }, [t]);

  const job = status?.current_job ?? null;
  const progress = liveProgress ?? job?.progress ?? null;

  return (
    <div className="app">
      <header className="app-header">
        <div className="brand">
          <span className="brand-name">NX Backup</span>
          {status && <span className="brand-version">v{status.version}</span>}
        </div>
        <nav className="tabs">
          {TABS.map((item) => (
            <button
              key={item.id}
              className={item.id === tab ? "tab tab-active" : "tab"}
              onClick={() => setTab(item.id)}
            >
              {t(item.key)}
            </button>
          ))}
        </nav>
        <div className="header-right">
          <select
            className="langpick"
            value={lang}
            onChange={(e) => setLang(e.target.value as Lang)}
            title={t("lang.label")}
            aria-label={t("lang.label")}
          >
            <option value="vi">Tiếng Việt</option>
            <option value="en">English</option>
          </select>
          <div className={connected ? "daemon-ok" : "daemon-down"}>
            {connected ? t("header.daemonOk") : t("header.daemonDown")}
          </div>
        </div>
      </header>

      {!connected && (
        <div className="banner banner-error">
          <strong>{t("banner.noDaemonTitle")}</strong> {error}
          <div className="banner-hint">
            {t("banner.noDaemonHint")} <code>systemctl status nxbackupd</code>
          </div>
        </div>
      )}

      {job && progress && (
        <JobBar
          label={t(`job.${job.kind}`)}
          progress={progress}
          onCancel={() => api.cancelJob().catch((e) => setError(String(e)))}
        />
      )}

      <main className="content">
        {tab === "overview" && (
          <Overview
            status={status}
            dataVersion={dataVersion}
            busy={job !== null}
            onError={setError}
            onRefresh={refreshStatus}
          />
        )}
        {tab === "snapshots" && (
          <SnapshotBrowser
            dataVersion={dataVersion}
            busy={job !== null}
            onError={setError}
          />
        )}
        {tab === "settings" && (
          <Settings dataVersion={dataVersion} onError={setError} />
        )}
      </main>

      {error && connected && (
        <div className="banner banner-error">
          {error}
          <button className="banner-close" onClick={() => setError(null)}>
            {t("banner.close")}
          </button>
        </div>
      )}

      <LogPanel logs={logs} open={showLogs} onToggle={() => setShowLogs((v) => !v)} />
    </div>
  );
}

function JobBar({
  label,
  progress,
  onCancel,
}: {
  label: string;
  progress: Progress;
  onCancel: () => void;
}) {
  const { t } = useI18n();
  const percent = Math.round((progress.percent || 0) * 100);
  // The btrfs snapshot stage has nothing to measure, so show an indeterminate
  // bar rather than sitting at 0% and looking frozen.
  const indeterminate = progress.bytes_total === 0 && percent === 0;

  return (
    <div className="jobbar">
      <div className="jobbar-top">
        <span className="jobbar-label">
          {label} — {progress.phase || t("job.running")}
        </span>
        {!indeterminate && <span className="jobbar-percent">{percent}%</span>}
        <button className="btn btn-small" onClick={onCancel}>
          {t("job.cancel")}
        </button>
      </div>
      <div className="progress">
        <div
          className={indeterminate ? "progress-fill progress-pulse" : "progress-fill"}
          style={{ width: indeterminate ? "100%" : `${percent}%` }}
        />
      </div>
      {progress.current_file && (
        <div className="jobbar-file" title={progress.current_file}>
          {progress.current_file}
        </div>
      )}
    </div>
  );
}

function LogPanel({
  logs,
  open,
  onToggle,
}: {
  logs: LogLine[];
  open: boolean;
  onToggle: () => void;
}) {
  const { t } = useI18n();
  const endRef = useRef<HTMLDivElement>(null);

  useEffect(() => {
    if (open) endRef.current?.scrollIntoView({ block: "end" });
  }, [logs, open]);

  return (
    <div className={open ? "logpanel logpanel-open" : "logpanel"}>
      <button className="logpanel-toggle" onClick={onToggle}>
        {t("log.title")} {logs.length > 0 && `(${logs.length})`} {open ? "▾" : "▸"}
      </button>
      {open && (
        <div className="logpanel-body">
          {logs.length === 0 && <div className="log-empty">{t("log.empty")}</div>}
          {logs.map((entry, index) => (
            <div key={index} className={`log log-${entry.level}`}>
              <span className="log-time">{entry.at}</span>
              <span className="log-text">{entry.line}</span>
            </div>
          ))}
          <div ref={endRef} />
        </div>
      )}
    </div>
  );
}
