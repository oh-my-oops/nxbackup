import { useCallback, useEffect, useState } from "react";
import { api } from "../api";
import { useI18n } from "../i18n";

/// Parent path; "/" is where it stops.
function parentOf(path: string): string {
  const trimmed = path.replace(/\/+$/, "");
  const cut = trimmed.lastIndexOf("/");
  return cut <= 0 ? "/" : trimmed.slice(0, cut);
}

function join(path: string, name: string): string {
  return path === "/" ? `/${name}` : `${path}/${name}`;
}

export function DirectoryPicker({
  initialPath,
  onPick,
  onCancel,
}: {
  initialPath: string;
  onPick: (path: string) => void;
  onCancel: () => void;
}) {
  const { t } = useI18n();
  const [path, setPath] = useState("/");
  const [dirs, setDirs] = useState<string[]>([]);
  const [loading, setLoading] = useState(true);
  const [error, setError] = useState<string | null>(null);
  const [newName, setNewName] = useState("");

  const load = useCallback(async (target: string) => {
    setLoading(true);
    setError(null);
    try {
      setDirs(await api.listRemoteDirs(target));
      setPath(target);
    } catch (e) {
      setError(String(e));
    } finally {
      setLoading(false);
    }
  }, []);

  useEffect(() => {
    // Open at the directory currently configured. On a fresh install the repo
    // directory usually does not exist yet, so walk up to the parent and then
    // to the root instead of failing.
    (async () => {
      for (const candidate of [initialPath, parentOf(initialPath), "/"]) {
        if (!candidate) continue;
        try {
          setDirs(await api.listRemoteDirs(candidate));
          setPath(candidate);
          setLoading(false);
          return;
        } catch {
          // try one level up
        }
      }
      setError(t("picker.readError"));
      setLoading(false);
    })();
  }, [initialPath, t]);

  const create = async () => {
    const name = newName.trim();
    if (!name) return;
    try {
      await api.createRemoteDir(join(path, name));
      setNewName("");
      await load(path);
    } catch (e) {
      setError(String(e));
    }
  };

  const segments = path.split("/").filter(Boolean);

  return (
    <div className="modal-backdrop" onClick={onCancel}>
      <div className="modal" onClick={(e) => e.stopPropagation()}>
        <div className="panel-title">{t("picker.title")}</div>

        <div className="breadcrumb">
          <button className="crumb" onClick={() => load("/")}>
            /
          </button>
          {segments.map((segment, index) => {
            const full = "/" + segments.slice(0, index + 1).join("/");
            return (
              <span key={full}>
                {index > 0 && <span className="crumb-sep">/</span>}
                <button className="crumb" onClick={() => load(full)}>
                  {segment}
                </button>
              </span>
            );
          })}
        </div>

        {error && <div className="banner banner-error">{error}</div>}

        <div className="dirlist">
          {path !== "/" && (
            <button className="diritem" onClick={() => load(parentOf(path))}>
              ⬆ ..
            </button>
          )}
          {loading && <div className="card-empty">{t("picker.reading")}</div>}
          {!loading && dirs.length === 0 && !error && (
            <div className="card-empty">{t("picker.noSubdirs")}</div>
          )}
          {!loading &&
            dirs.map((name) => (
              <button
                key={name}
                className="diritem"
                onDoubleClick={() => load(join(path, name))}
                onClick={() => load(join(path, name))}
              >
                📁 {name}
              </button>
            ))}
        </div>

        <div className="row">
          <input
            className="newdir"
            placeholder={t("picker.newDirPlaceholder")}
            value={newName}
            onChange={(e) => setNewName(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && create()}
            spellCheck={false}
          />
          <button className="btn btn-small" disabled={!newName.trim()} onClick={create}>
            {t("picker.createHere")}
          </button>
        </div>

        <div className="modal-footer">
          <div className="modal-path">
            {t("picker.willUse")} <code>{path}</code>
          </div>
          <button className="btn btn-primary" onClick={() => onPick(path)}>
            {t("picker.pick")}
          </button>
          <button className="btn" onClick={onCancel}>
            {t("picker.cancel")}
          </button>
        </div>
      </div>
    </div>
  );
}
