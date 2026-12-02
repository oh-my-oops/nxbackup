import { useEffect, useState } from "react";
import { api, type Config, type ConnectionResult, type ExcludeRule } from "../api";
import { useI18n } from "../i18n";
import { DirectoryPicker } from "./DirectoryPicker";
import { PasswordForm } from "./PasswordForm";
import { ScheduleEditor } from "./ScheduleEditor";

export function Settings({
  dataVersion,
  onError,
}: {
  dataVersion: number;
  onError: (message: string) => void;
}) {
  const { t } = useI18n();
  const [config, setConfig] = useState<Config | null>(null);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [testing, setTesting] = useState(false);
  const [picking, setPicking] = useState(false);
  const [testResult, setTestResult] = useState<ConnectionResult | null>(null);

  useEffect(() => {
    api
      .getConfig()
      .then(setConfig)
      .catch((e) => onError(String(e)));
  }, [dataVersion, onError]);

  if (!config) return <div className="card-empty">{t("settings.loading")}</div>;

  const update = (patch: Partial<Config>) => {
    setConfig({ ...config, ...patch });
    setSaved(false);
  };

  const save = async () => {
    setSaving(true);
    try {
      await api.setConfig(config);
      setSaved(true);
    } catch (e) {
      onError(String(e));
    } finally {
      setSaving(false);
    }
  };

  const test = async () => {
    setTesting(true);
    setTestResult(null);
    try {
      setTestResult(await api.testConnection());
    } catch (e) {
      onError(String(e));
    } finally {
      setTesting(false);
    }
  };

  const excludedCount = config.excludes.filter((rule) => rule.enabled).length;
  // Bound to a const so TypeScript keeps the narrowed type inside the
  // onChange callbacks below.
  const sftp = config.repo.kind === "sftp" ? config.repo : null;
  const local = config.repo.kind === "local" ? config.repo : null;

  return (
    <div className="stack">
      {picking && (
        <DirectoryPicker
          initialPath={config.repo.path}
          onCancel={() => setPicking(false)}
          onPick={(path) => {
            update({ repo: { ...config.repo, path } });
            setPicking(false);
          }}
        />
      )}

      <div className="panel">
        <div className="panel-title">{t("settings.target")}</div>
        <label className="field">
          <span>{t("settings.storageKind")}</span>
          <select
            value={config.repo.kind}
            onChange={(e) =>
              update({
                repo:
                  e.target.value === "sftp"
                    ? {
                        kind: "sftp",
                        host: "",
                        user: "",
                        port: 22,
                        path: "/Backup/nxbackup",
                        identity_file: "/etc/nxbackup/id_ed25519",
                      }
                    : { kind: "local", path: "/mnt/backup" },
              })
            }
          >
            <option value="sftp">{t("settings.kindSftp")}</option>
            <option value="local">{t("settings.kindLocal")}</option>
          </select>
        </label>

        {sftp && (
          <div className="grid2">
            <label className="field">
              <span>{t("settings.host")}</span>
              <input
                value={sftp.host}
                onChange={(e) =>
                  update({ repo: { ...sftp, host: e.target.value } })
                }
                spellCheck={false}
              />
            </label>
            <label className="field">
              <span>{t("settings.user")}</span>
              <input
                value={sftp.user}
                onChange={(e) =>
                  update({ repo: { ...sftp, user: e.target.value } })
                }
                spellCheck={false}
              />
            </label>
            <label className="field">
              <span>{t("settings.port")}</span>
              <input
                type="number"
                value={sftp.port}
                onChange={(e) =>
                  update({
                    repo: { ...sftp, port: Number(e.target.value) || 22 },
                  })
                }
              />
            </label>
            <label className="field">
              <span>{t("settings.identityFile")}</span>
              <input
                value={sftp.identity_file}
                onChange={(e) =>
                  update({
                    repo: { ...sftp, identity_file: e.target.value },
                  })
                }
                spellCheck={false}
              />
            </label>
            <label className="field field-wide">
              <span>{t("settings.repoPath")}</span>
              <div className="input-with-button">
                <input
                  value={sftp.path}
                  onChange={(e) =>
                    update({ repo: { ...sftp, path: e.target.value } })
                  }
                  spellCheck={false}
                />
                <button
                  type="button"
                  className="btn btn-small"
                  onClick={() => setPicking(true)}
                >
                  {t("settings.choose")}
                </button>
              </div>
            </label>
          </div>
        )}

        {local && (
          <label className="field">
            <span>{t("settings.localPath")}</span>
            <div className="input-with-button">
              <input
                value={local.path}
                onChange={(e) =>
                  update({ repo: { kind: "local", path: e.target.value } })
                }
                spellCheck={false}
              />
              <button
                type="button"
                className="btn btn-small"
                onClick={() => setPicking(true)}
              >
                {t("settings.choose")}
              </button>
            </div>
          </label>
        )}

        <div className="row">
          <button className="btn" disabled={testing} onClick={test}>
            {testing ? t("settings.testing") : t("settings.testConn")}
          </button>
          {testResult && (
            <span className={testResult.ok ? "test-ok" : "test-bad"}>
              {testResult.detail}
            </span>
          )}
        </div>
        <div className="panel-note">{t("settings.testNote")}</div>
      </div>

      <div className="panel">
        <div className="panel-title">{t("settings.schedule")}</div>
        <label className="checkline">
          <input
            type="checkbox"
            checked={config.schedule.enabled}
            onChange={(e) =>
              update({
                schedule: { ...config.schedule, enabled: e.target.checked },
              })
            }
          />
          <span>{t("settings.autoBackup")}</span>
        </label>
        <ScheduleEditor
          value={config.schedule.on_calendar}
          onChange={(on_calendar) =>
            update({ schedule: { ...config.schedule, on_calendar } })
          }
        />
      </div>

      <div className="panel">
        <div className="panel-title">{t("settings.retention")}</div>
        <div className="grid5">
          {(
            [
              ["keep_last", "settings.keepLast"],
              ["keep_daily", "settings.keepDaily"],
              ["keep_weekly", "settings.keepWeekly"],
              ["keep_monthly", "settings.keepMonthly"],
              ["keep_yearly", "settings.keepYearly"],
            ] as const
          ).map(([key, labelKey]) => (
            <label className="field" key={key}>
              <span>{t(labelKey)}</span>
              <input
                type="number"
                min={0}
                value={config.retention[key]}
                onChange={(e) =>
                  update({
                    retention: {
                      ...config.retention,
                      [key]: Number(e.target.value) || 0,
                    },
                  })
                }
              />
            </label>
          ))}
        </div>
        <label className="checkline">
          <input
            type="checkbox"
            checked={config.retention.auto_prune}
            onChange={(e) =>
              update({
                retention: { ...config.retention, auto_prune: e.target.checked },
              })
            }
          />
          <span>{t("settings.autoPrune")}</span>
        </label>
      </div>

      <div className="panel">
        <div className="panel-title">{t("settings.sources")}</div>
        {config.sources.map((source, index) => (
          <label className="checkline" key={source.mount_at || "/"}>
            <input
              type="checkbox"
              checked={source.enabled}
              onChange={(e) => {
                const sources = [...config.sources];
                sources[index] = { ...source, enabled: e.target.checked };
                update({ sources });
              }}
            />
            <span>
              {t(`src.${source.subvol || source.bind_path}`, undefined, source.label)}
              <span className="muted">
                {source.bind_path
                  ? t("settings.bindNote", { path: source.bind_path })
                  : t("settings.subvolNote", { name: source.subvol })}
              </span>
            </span>
          </label>
        ))}
      </div>

      <div className="panel">
        <div className="panel-title">
          {t("settings.excludes", {
            on: excludedCount,
            total: config.excludes.length,
          })}
        </div>
        <div className="panel-note">{t("settings.excludesNote")}</div>
        <div className="excludes">
          {config.excludes.map((rule, index) => (
            <div className="exc-row" key={rule.pattern}>
              <label className="checkline">
                <input
                  type="checkbox"
                  checked={rule.enabled}
                  onChange={(e) => {
                    const excludes = [...config.excludes];
                    excludes[index] = { ...rule, enabled: e.target.checked };
                    update({ excludes });
                  }}
                />
                <span>
                  {t(`exc.${rule.pattern}`, undefined, rule.label)}
                  {rule.note && (
                    <span className="badge">
                      {t(`exc.note.${rule.pattern}`, undefined, rule.note)}
                    </span>
                  )}
                  <span className="muted mono"> {rule.pattern}</span>
                </span>
              </label>
              {/* Only rules the user added can be deleted. Turning a default
                  off is a decision; deleting it loses the measured size note
                  that explains why it was there. */}
              {rule.custom && (
                <button
                  type="button"
                  className="exc-remove"
                  title={t("exc.remove")}
                  aria-label={t("exc.remove")}
                  onClick={() =>
                    update({
                      excludes: config.excludes.filter((_, i) => i !== index),
                    })
                  }
                >
                  ×
                </button>
              )}
            </div>
          ))}
        </div>
        <ExcludeAdder
          rules={config.excludes}
          onAdd={(rule) => update({ excludes: [...config.excludes, rule] })}
        />
        <label className="checkline">
          <input
            type="checkbox"
            checked={config.exclude_caches}
            onChange={(e) => update({ exclude_caches: e.target.checked })}
          />
          <span>
            {t("settings.excludeCaches")}
            <span className="muted">{t("settings.excludeCachesNote")}</span>
          </span>
        </label>
      </div>

      <PasswordPanel />

      <div className="row sticky-save">
        <button className="btn btn-primary" disabled={saving} onClick={save}>
          {saving ? t("settings.saving") : t("settings.save")}
        </button>
        {saved && <span className="test-ok">{t("settings.saved")}</span>}
      </div>
    </div>
  );
}



/// Add an exclusion by hand.
///
/// Two kinds, because restic only really has two: a pattern that starts with
/// "/" is matched against the absolute path, anything else is matched against
/// every path component. A file and a folder are the same rule to restic — one
/// path either way — so they are not offered as separate choices.
function ExcludeAdder({
  rules,
  onAdd,
}: {
  rules: ExcludeRule[];
  onAdd: (rule: ExcludeRule) => void;
}) {
  const { t } = useI18n();
  const [kind, setKind] = useState<"path" | "pattern">("path");
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);

  const submit = () => {
    const raw = text.trim();
    if (!raw) return;
    // A trailing slash stops restic matching the directory itself.
    const pattern = kind === "path" ? raw.replace(/\/+$/, "") : raw;
    if (kind === "path" && !pattern.startsWith("/")) {
      setError(t("exc.errNotAbsolute"));
      return;
    }
    if (rules.some((rule) => rule.pattern === pattern)) {
      setError(t("exc.errDuplicate"));
      return;
    }
    onAdd({ pattern, label: pattern, note: "", custom: true, enabled: true });
    setText("");
    setError(null);
  };

  return (
    <div className="exc-add">
      <div className="segmented">
        {(["path", "pattern"] as const).map((option) => (
          <button
            key={option}
            type="button"
            className={option === kind ? "seg seg-active" : "seg"}
            onClick={() => {
              setKind(option);
              setError(null);
            }}
          >
            {t(`exc.kind.${option}`)}
          </button>
        ))}
      </div>
      <div className="input-with-button">
        <input
          value={text}
          spellCheck={false}
          placeholder={t(`exc.placeholder.${kind}`)}
          onChange={(e) => {
            setText(e.target.value);
            setError(null);
          }}
          onKeyDown={(e) => {
            if (e.key === "Enter") {
              e.preventDefault();
              submit();
            }
          }}
        />
        <button
          type="button"
          className="btn btn-small"
          onClick={submit}
          disabled={text.trim().length === 0}
        >
          {t("exc.addButton")}
        </button>
      </div>
      <div className="exc-hint">
        {error ? <span className="exc-bad">{error}</span> : t(`exc.hint.${kind}`)}
      </div>
    </div>
  );
}

function PasswordPanel() {
  const { t } = useI18n();
  const [open, setOpen] = useState(false);

  return (
    <div className="panel">
      <div className="panel-title">{t("pw.section")}</div>
      {open ? (
        <PasswordForm mode="change" dismissible onClose={() => setOpen(false)} />
      ) : (
        <>
          <p className="panel-note">{t("pw.sectionNote")}</p>
          <div className="row">
            <button className="btn" onClick={() => setOpen(true)}>
              {t("pw.changeButton")}
            </button>
          </div>
        </>
      )}
    </div>
  );
}
