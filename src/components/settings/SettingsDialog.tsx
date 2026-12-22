import { t, localizeError } from "../../i18n";
import { CircleAlert, TriangleAlert, X } from "lucide-react";
import { type ReactNode, useEffect, useId, useRef, useState } from "react";

interface SettingsDialogProps {
  title: string;
  message: string;
  onDismiss: () => void;
  actions: ReactNode;
  children?: ReactNode;
  tone?: "error" | "warning";
  busy?: boolean;
  open?: boolean;
}

function SettingsDialog({
  title, message, onDismiss, actions, children, tone, busy = false, open = true,
}: SettingsDialogProps) {
  const dialog = useRef<HTMLDialogElement>(null);
  const titleId = useId();
  const messageId = useId();
  const Icon = tone === "warning" ? TriangleAlert : CircleAlert;

  useEffect(() => {
    if (!open) return;
    const modal = dialog.current;
    modal?.showModal();
    return () => modal?.close();
  }, [open]);

  return (
    <dialog
      ref={dialog}
      className="settings-dialog"
      role={tone ? "alertdialog" : undefined}
      aria-labelledby={titleId}
      aria-describedby={messageId}
      onCancel={(event) => {
        event.preventDefault();
        if (!busy) onDismiss();
      }}
      onClick={(event) => {
        if (!busy && event.target === event.currentTarget) onDismiss();
      }}
    >
      <div className="settings-dialog-panel">
        <header className="settings-dialog-header">
          <h2 id={titleId}>
            {tone && <Icon className="settings-dialog-icon" data-tone={tone} size={20} aria-hidden="true" />}
            {title}
          </h2>
          <button type="button" className="settings-btn settings-dialog-close"
            aria-label={t("关闭对话框")} disabled={busy} onClick={onDismiss}>
            <X size={16} aria-hidden="true" />
          </button>
        </header>
        <p id={messageId}>{tone ? localizeError(message) : message}</p>
        {children}
        <footer className="settings-dialog-actions">{actions}</footer>
      </div>
    </dialog>
  );
}

export function ConnectionDetails({ client, guidance, error, children }: {
  client: "TS6" | "TS3";
  guidance: string;
  error?: string | null;
  children: ReactNode;
}) {
  const [open, setOpen] = useState(false);
  const title = `${client} · ${t("连接详情")}`;
  const close = () => setOpen(false);
  return (
    <>
      <button type="button" className="settings-btn" aria-haspopup="dialog"
        aria-label={title} onClick={() => setOpen(true)}>{t("连接详情")}</button>
      <SettingsDialog open={open} title={title} message={guidance} onDismiss={close}
        actions={<button type="button" className="settings-btn" onClick={close}>{t("知道了")}</button>}>
        <dl className="connection-facts">{children}</dl>
        {error && <p><strong>{t("最近错误")}</strong><br />{localizeError(error)}</p>}
      </SettingsDialog>
    </>
  );
}

export function SettingsAlert({
  message, tone, onDismiss,
}: {
  message: string;
  tone: "error" | "warning";
  onDismiss: () => void;
}) {
  return (
    <SettingsDialog
      title={tone === "warning" ? t("提醒") : t("操作未完成")}
      message={message}
      tone={tone}
      onDismiss={onDismiss}
      actions={<button type="button" className="settings-btn settings-btn--primary"
        autoFocus onClick={onDismiss}>{t("知道了")}</button>}
    />
  );
}

export function CloseBehaviorDialog({
  busy, onDismiss, onChoose,
}: {
  busy: boolean;
  onDismiss: () => void;
  onChoose: (minimizeToTray: boolean, remember: boolean) => void;
}) {
  const [remember, setRemember] = useState(false);
  return (
    <SettingsDialog
      title={t("关闭主窗口")}
      message={t("关闭设置窗口后，要让悬浮窗继续运行吗？")}
      onDismiss={onDismiss}
      busy={busy}
      actions={
        <>
          <button type="button" className="settings-btn" disabled={busy} onClick={() => onChoose(false, remember)}>
            {t("退出软件")}
          </button>
          <button type="button" className="settings-btn settings-btn--primary" autoFocus
            disabled={busy} onClick={() => onChoose(true, remember)}>
            {t("最小化到托盘")}
          </button>
        </>
      }
    >
      <label className="settings-dialog-checkbox">
        <input type="checkbox" checked={remember} disabled={busy}
          onChange={(event) => setRemember(event.currentTarget.checked)} />
        {t("记住我的选择，不再提示")}
      </label>
    </SettingsDialog>
  );
}
