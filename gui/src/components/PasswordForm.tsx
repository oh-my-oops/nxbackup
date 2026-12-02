import { useState } from "react";
import { api } from "../api";
import { useI18n } from "../i18n";

/// Must match MIN_PASSWORD_LEN in the daemon. The daemon is the authority;
/// checking here only tells the user before they hit save.
const MIN_LEN = 12;

export function PasswordForm({
  mode,
  dismissible = false,
  onSaved,
  onClose,
}: {
  mode: "set" | "change";
  /// Show a cancel button. Off during first-time setup, where there is nothing
  /// to go back to.
  dismissible?: boolean;
  /// Fired the moment the save succeeds, so the parent can refresh state while
  /// the confirmation stays on screen.
  onSaved?: () => void;
  /// Fired when the user dismisses the form, whether or not anything was saved.
  onClose?: () => void;
}) {
  const { t } = useI18n();
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [reveal, setReveal] = useState(false);
  const [saving, setSaving] = useState(false);
  const [saved, setSaved] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const tooShort = password.length > 0 && password.length < MIN_LEN;
  const mismatch = confirm.length > 0 && confirm !== password;
  const ready = password.length >= MIN_LEN && confirm === password && !saving;

  const submit = async () => {
    setSaving(true);
    setError(null);
    try {
      await api.setRepoPassword(password);
      setPassword("");
      setConfirm("");
      setSaved(true);
      onSaved?.();
    } catch (e) {
      setError(String(e));
    } finally {
      setSaving(false);
    }
  };

  // The confirmation stays until it is dismissed by hand. "Write this down" is
  // the single most important sentence in the app, and it is worthless if it
  // disappears on its own a moment after it appears.
  if (saved) {
    return (
      <>
        <div className="pw-saved">
          <strong>{t("pw.savedTitle")}</strong>
          <p>{t("pw.savedBody")}</p>
        </div>
        <div className="row">
          <button
            className="btn btn-primary"
            onClick={() => {
              setSaved(false);
              onClose?.();
            }}
          >
            {t("pw.savedClose")}
          </button>
        </div>
      </>
    );
  }

  return (
    <form
      className="pw-form"
      onSubmit={(e) => {
        e.preventDefault();
        if (ready) submit();
      }}
    >
      <p className="pw-intro">{t(`pw.intro.${mode}`)}</p>

      <div className="pw-fields">
        <label className="pw-field">
          <span className="pw-label">{t("pw.field")}</span>
          <input
            type={reveal ? "text" : "password"}
            value={password}
            autoComplete="new-password"
            onChange={(e) => setPassword(e.target.value)}
          />
        </label>
        <label className="pw-field">
          <span className="pw-label">{t("pw.confirm")}</span>
          <input
            type={reveal ? "text" : "password"}
            value={confirm}
            autoComplete="new-password"
            onChange={(e) => setConfirm(e.target.value)}
          />
        </label>
        <button
          type="button"
          className="btn btn-quiet"
          onClick={() => setReveal((v) => !v)}
        >
          {reveal ? t("pw.hide") : t("pw.show")}
        </button>
      </div>

      <div className="pw-hint">
        {tooShort && <span className="pw-bad">{t("pw.tooShort", { n: MIN_LEN })}</span>}
        {!tooShort && mismatch && <span className="pw-bad">{t("pw.mismatch")}</span>}
        {!tooShort && !mismatch && <span>{t("pw.rule", { n: MIN_LEN })}</span>}
      </div>

      <p className="pw-warn">{t("pw.warning")}</p>

      <div className="row">
        <button className="btn btn-primary" type="submit" disabled={!ready}>
          {saving ? t("pw.saving") : t(`pw.save.${mode}`)}
        </button>
        {dismissible && (
          <button className="btn" type="button" onClick={onClose}>
            {t("pw.cancel")}
          </button>
        )}
      </div>

      {error && <div className="pw-error">{error}</div>}
    </form>
  );
}
