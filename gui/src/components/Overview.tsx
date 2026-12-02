import { useEffect, useState } from "react";
import { api, formatBytes, type DaemonStatus, type RepoStats } from "../api";
import { useI18n } from "../i18n";
import { PasswordForm } from "./PasswordForm";

export function Overview({
  status,
  dataVersion,
  busy,
  onError,
  onRefresh,
}: {
  status: DaemonStatus | null;
  dataVersion: number;
  busy: boolean;
  onError: (message: string) => void;
  onRefresh: () => void;
}) {
  const { t, formatTime, formatNumber } = useI18n();
  const [stats, setStats] = useState<RepoStats | null>(null);
  const [statsError, setStatsError] = useState<string | null>(null);

  useEffect(() => {
    if (!status?.repo_initialized) {
      setStats(null);
      return;
    }
    let cancelled = false;
    api
      .getRepoStats()
      .then((next) => {
        if (!cancelled) {
          setStats(next);
          setStatsError(null);
        }
      })
      .catch((e) => {
        // The repository on the NAS can be temporarily unreachable; that is
        // not an app-wide failure, so keep it inside this card.
        if (!cancelled) setStatsError(String(e));
      });
    return () => {
      cancelled = true;
    };
  }, [status?.repo_initialized, dataVersion]);

  const last = status?.last_backup ?? null;

  const needsPassword = status !== null && !status.password_set;

  // Opened by the missing password, but closed only by hand. Tying it to
  // `needsPassword` alone meant the five-second status poll tore the panel away
  // the instant the password saved, taking the "write it down" note with it.
  const [setupOpen, setSetupOpen] = useState(false);
  useEffect(() => {
    if (needsPassword) setSetupOpen(true);
  }, [needsPassword]);

  return (
    <div className="stack">
      {setupOpen && (
        <div className={needsPassword ? "panel panel-critical" : "panel"}>
          {needsPassword && (
            <>
              <div className="panel-title">{t("pw.blockTitle")}</div>
              <p>{t("pw.blockBody")}</p>
            </>
          )}
          <PasswordForm
            mode="set"
            onSaved={onRefresh}
            onClose={() => {
              setSetupOpen(false);
              onRefresh();
            }}
          />
        </div>
      )}

      {!needsPassword && !status?.repo_initialized && (
        <div className="banner banner-warn">
          <strong>{t("overview.repoNotInitTitle")}</strong>{" "}
          {t("overview.repoNotInitBody")}
        </div>
      )}

      <div className="cards">
        <div className="card">
          <div className="card-title">{t("overview.lastBackup")}</div>
          {!last && <div className="card-empty">{t("overview.never")}</div>}
          {last && (
            <>
              <div className="card-value">{formatTime(last.finished_at)}</div>
              <OutcomeLine record={last} />
            </>
          )}
        </div>

        <div className="card">
          <div className="card-title">{t("overview.nextRun")}</div>
          <div className="card-value">
            {status?.next_scheduled
              ? formatTime(status.next_scheduled)
              : t("overview.noSchedule")}
          </div>
          <div className="card-note">
            {status?.next_scheduled
              ? t("overview.catchUp")
              : t("overview.enableSchedule")}
          </div>
        </div>

        <div className="card">
          <div className="card-title">{t("overview.repoSize")}</div>
          {!status?.repo_initialized && (
            <div className="card-empty">{t("overview.noRepo")}</div>
          )}
          {status?.repo_initialized && statsError && (
            <div className="card-empty card-clamp" title={statsError}>
              {statsError}
            </div>
          )}
          {status?.repo_initialized && !statsError && !stats && (
            <div className="card-empty">{t("overview.reading")}</div>
          )}
          {stats && (
            <>
              <div className="card-value">{formatBytes(stats.repo_size)}</div>
              <div className="card-note">
                {t("overview.statsDetail", {
                  snapshots: stats.snapshot_count,
                  files: formatNumber(stats.file_count),
                })}
                {stats.raw_size > 0 &&
                  t("overview.savedVsRaw", {
                    percent: Math.round(
                      (1 - stats.repo_size / stats.raw_size) * 100,
                    ),
                    raw: formatBytes(stats.raw_size),
                  })}
              </div>
            </>
          )}
        </div>
      </div>

      <div className="panel">
        <div className="panel-title">{t("overview.actions")}</div>
        <div className="row">
          <button
            className="btn btn-primary"
            disabled={busy || needsPassword}
            onClick={() => api.startBackup().catch((e) => onError(String(e)))}
          >
            {t("overview.backupNow")}
          </button>
          <button
            className="btn"
            disabled={busy || !status?.repo_initialized}
            onClick={() => api.startCheck().catch((e) => onError(String(e)))}
          >
            {t("overview.checkIntegrity")}
          </button>
          <button
            className="btn"
            disabled={busy || !status?.repo_initialized}
            onClick={() => api.startPrune().catch((e) => onError(String(e)))}
          >
            {t("overview.pruneNow")}
          </button>
        </div>
        {busy && <div className="panel-note">{t("overview.busyNote")}</div>}
      </div>

      <div className="panel panel-critical">
        <div className="panel-title">{t("overview.onceTitle")}</div>
        <p>{t("overview.passwordWarning")}</p>
        <p className="panel-note">{t("overview.testRestoreNote")}</p>
      </div>
    </div>
  );
}

function OutcomeLine({ record }: { record: DaemonStatus["last_backup"] }) {
  const { t, formatDuration, formatNumber } = useI18n();
  if (!record) return null;
  const seconds =
    (new Date(record.finished_at).getTime() -
      new Date(record.started_at).getTime()) /
    1000;

  if (record.outcome.result === "success") {
    const summary = record.outcome.summary;
    return (
      <div className="card-note card-ok">
        {t("overview.successAfter", { duration: formatDuration(seconds) })}
        {summary &&
          t("overview.summaryDetail", {
            new: formatNumber(summary.files_new),
            changed: formatNumber(summary.files_changed),
            added: formatBytes(summary.data_added),
          })}
      </div>
    );
  }
  if (record.outcome.result === "cancelled") {
    return <div className="card-note card-warn">{t("overview.cancelled")}</div>;
  }
  const message = record.outcome.message;
  return (
    <div className="card-note card-bad card-clamp" title={message}>
      {t("overview.failed", { job: t(`job.${record.kind}`), message })}
    </div>
  );
}
