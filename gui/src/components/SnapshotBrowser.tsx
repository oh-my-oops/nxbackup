import { useCallback, useEffect, useState } from "react";
import { api, formatBytes, type FileEntry, type SnapshotInfo } from "../api";
import { useI18n } from "../i18n";

const DEFAULT_TARGET = "/tmp/nxbackup-restore";

export function SnapshotBrowser({
  dataVersion,
  busy,
  onError,
}: {
  dataVersion: number;
  busy: boolean;
  onError: (message: string) => void;
}) {
  const { t, formatTime } = useI18n();
  const [snapshots, setSnapshots] = useState<SnapshotInfo[]>([]);
  const [selected, setSelected] = useState<SnapshotInfo | null>(null);
  const [path, setPath] = useState("/");
  const [entries, setEntries] = useState<FileEntry[]>([]);
  const [loading, setLoading] = useState(false);
  const [listLoading, setListLoading] = useState(true);
  const [target, setTarget] = useState(DEFAULT_TARGET);
  const [restorePath, setRestorePath] = useState<string | null>(null);

  useEffect(() => {
    // Without this flag an empty list looks identical to a list still on its
    // way, and reading the repository over SFTP is not instant — so the panel
    // claimed there were no snapshots when there were five.
    setListLoading(true);
    api
      .listSnapshots()
      .then(setSnapshots)
      .catch((e) => onError(String(e)))
      .finally(() => setListLoading(false));
  }, [dataVersion, onError]);

  const browse = useCallback(
    async (snapshot: SnapshotInfo, nextPath: string) => {
      setLoading(true);
      try {
        setEntries(await api.listFiles(snapshot.id, nextPath));
        setPath(nextPath);
      } catch (e) {
        onError(String(e));
      } finally {
        setLoading(false);
      }
    },
    [onError],
  );

  const select = (snapshot: SnapshotInfo) => {
    setSelected(snapshot);
    setRestorePath(null);
    browse(snapshot, "/");
  };

  const segments = path.split("/").filter(Boolean);

  return (
    <div className="browser">
      <aside className="snaplist">
        <div className="panel-title">
          {t("snap.title", { count: snapshots.length })}
        </div>
        {listLoading && <div className="card-empty">{t("snap.loading")}</div>}
        {!listLoading && snapshots.length === 0 && (
          <div className="card-empty">{t("snap.none")}</div>
        )}
        {snapshots.map((snapshot) => (
          <button
            key={snapshot.id}
            className={
              selected?.id === snapshot.id ? "snapitem snapitem-active" : "snapitem"
            }
            onClick={() => select(snapshot)}
          >
            <div className="snapitem-time">{formatTime(snapshot.time)}</div>
            <div className="snapitem-meta">
              {snapshot.short_id}
              {snapshot.size !== null && ` · ${formatBytes(snapshot.size)}`}
            </div>
          </button>
        ))}
      </aside>

      <section className="filepane">
        {!selected && <div className="card-empty">{t("snap.selectHint")}</div>}

        {selected && (
          <>
            <div className="breadcrumb">
              <button className="crumb" onClick={() => browse(selected, "/")}>
                /
              </button>
              {segments.map((segment, index) => {
                const full = "/" + segments.slice(0, index + 1).join("/");
                return (
                  <span key={full}>
                    {/* Nút gốc đã là dấu "/", thêm nữa thành "//" */}
                    {index > 0 && <span className="crumb-sep">/</span>}
                    <button className="crumb" onClick={() => browse(selected, full)}>
                      {segment}
                    </button>
                  </span>
                );
              })}
              <button
                className="btn btn-small btn-restore-here"
                onClick={() => setRestorePath(path)}
              >
                {t("snap.restoreThisDir")}
              </button>
            </div>

            {loading && <div className="card-empty">{t("snap.reading")}</div>}
            {!loading && entries.length === 0 && (
              <div className="card-empty">{t("snap.emptyDir")}</div>
            )}

            {!loading && entries.length > 0 && (
              <table className="filetable">
                <thead>
                  <tr>
                    <th>{t("snap.colName")}</th>
                    <th className="num">{t("snap.colSize")}</th>
                    <th>{t("snap.colModified")}</th>
                    <th />
                  </tr>
                </thead>
                <tbody>
                  {entries.map((entry) => (
                    <tr key={entry.path}>
                      <td>
                        {entry.kind === "dir" ? (
                          <button
                            className="linkish"
                            onClick={() => browse(selected, entry.path)}
                          >
                            📁 {entry.name}
                          </button>
                        ) : (
                          <span className="filename">
                            {entry.kind === "symlink" ? "🔗" : "📄"} {entry.name}
                          </span>
                        )}
                      </td>
                      <td className="num">
                        {entry.kind === "dir" ? "—" : formatBytes(entry.size)}
                      </td>
                      <td>{entry.mtime ? formatTime(entry.mtime) : "—"}</td>
                      <td>
                        <button
                          className="btn btn-small"
                          onClick={() => setRestorePath(entry.path)}
                        >
                          {t("snap.restore")}
                        </button>
                      </td>
                    </tr>
                  ))}
                </tbody>
              </table>
            )}
          </>
        )}

        {restorePath && selected && (
          <RestoreForm
            snapshot={selected}
            sourcePath={restorePath}
            target={target}
            onTargetChange={setTarget}
            busy={busy}
            onCancel={() => setRestorePath(null)}
            onConfirm={() => {
              api
                .startRestore(selected.id, restorePath, target)
                .then(() => setRestorePath(null))
                .catch((e) => onError(String(e)));
            }}
          />
        )}
      </section>
    </div>
  );
}

function RestoreForm({
  snapshot,
  sourcePath,
  target,
  onTargetChange,
  busy,
  onCancel,
  onConfirm,
}: {
  snapshot: SnapshotInfo;
  sourcePath: string;
  target: string;
  onTargetChange: (value: string) => void;
  busy: boolean;
  onCancel: () => void;
  onConfirm: () => void;
}) {
  const { t, formatTime } = useI18n();
  const trimmed = target.trim();
  // Writing straight over a running system can leave the machine unbootable.
  // Not blocked — sometimes it is exactly the right thing — but say so plainly.
  const overwritesLiveSystem =
    trimmed === "/" || ["/etc", "/usr", "/var", "/boot"].some(
      (dir) => trimmed === dir || trimmed.startsWith(dir + "/"),
    );
  const overwritesHome = trimmed === "/home" || trimmed.startsWith("/home/");

  return (
    <div className="restorebox">
      <div className="panel-title">{t("restore.title")}</div>
      <dl className="kv">
        <dt>{t("restore.fromSnapshot")}</dt>
        <dd>
          {snapshot.short_id} · {formatTime(snapshot.time)}
        </dd>
        <dt>{t("restore.sourcePath")}</dt>
        <dd>
          <code>{sourcePath}</code>
        </dd>
      </dl>
      <label className="field">
        <span>{t("restore.targetDir")}</span>
        <input
          value={target}
          onChange={(e) => onTargetChange(e.target.value)}
          spellCheck={false}
        />
      </label>

      {overwritesLiveSystem && (
        <div className="banner banner-error">
          <strong>{t("restore.warnLabel")}</strong> <code>{trimmed}</code>{" "}
          {t("restore.warnLiveBody")}
        </div>
      )}
      {!overwritesLiveSystem && overwritesHome && (
        <div className="banner banner-warn">
          {t("restore.warnHomePrefix")} <code>{trimmed}</code>{" "}
          {t("restore.warnHomeSuffix")}
        </div>
      )}

      <div className="row">
        <button
          className="btn btn-primary"
          disabled={busy || trimmed === ""}
          onClick={onConfirm}
        >
          {t("restore.start")}
        </button>
        <button className="btn" onClick={onCancel}>
          {t("restore.cancel")}
        </button>
      </div>
    </div>
  );
}
