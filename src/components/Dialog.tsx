import { FormEvent, ReactNode, useEffect, useRef } from "react";
import { FolderOpen, X } from "lucide-react";
import { t } from "../i18n";

type DialogProps = {
  title: string;
  description?: ReactNode;
  children?: ReactNode;
  footer: ReactNode;
  wide?: boolean;
  onClose: () => void;
  onSubmit?: () => void;
};

/** Native modal dialog: the browser provides focus trapping, Escape, and the backdrop. */
export function Dialog({ title, description, children, footer, wide, onClose, onSubmit }: DialogProps) {
  const ref = useRef<HTMLDialogElement>(null);
  useEffect(() => {
    const dialog = ref.current;
    if (!dialog) return;
    // Keyboard users continue where they were. After a mouse click that would only leave a border.
    const opener = document.activeElement;
    const usesKeyboard = !!opener?.matches(":focus-visible");
    dialog.showModal();
    // Otherwise the browser picks the first button, which is the one that closes the dialog.
    (dialog.querySelector<HTMLElement>("[data-autofocus]") ?? dialog).focus();
    return () => {
      dialog.close();
      if (usesKeyboard && opener instanceof HTMLElement) opener.focus();
      else if (document.activeElement instanceof HTMLElement) document.activeElement.blur();
    };
  }, []);

  function submit(event: FormEvent) {
    event.preventDefault();
    onSubmit?.();
  }

  return (
    <dialog
      ref={ref}
      tabIndex={-1}
      className={wide ? "dialog wide" : "dialog"}
      aria-labelledby="dialog-title"
      onCancel={(event) => {
        event.preventDefault();
        onClose();
      }}
      onMouseDown={(event) => event.target === event.currentTarget && onClose()}
    >
      <form onSubmit={submit}>
        <header>
          <div>
            <h2 id="dialog-title">{title}</h2>
            {description && <p>{description}</p>}
          </div>
          <button type="button" className="icon-button" aria-label={t("action.close")} onClick={onClose}>
            <X />
          </button>
        </header>
        <div className="dialog-body">{children}</div>
        <footer>{footer}</footer>
      </form>
    </dialog>
  );
}

type FolderFieldProps = {
  label: string;
  value: string;
  placeholder?: string;
  onBrowse: () => void;
  onClear?: () => void;
};

/** Read-only folder with a native chooser. */
export function FolderField({ label, value, placeholder = t("field.chooseFolder"), onBrowse, onClear }: FolderFieldProps) {
  return (
    <div className="field">
      <span className="field-label">{label}</span>
      <div className="folder-field">
        <FolderOpen />
        <span className={value ? "literal" : "placeholder"} title={value}>{value || placeholder}</span>
        {value && onClear && (
          <button type="button" className="button quiet" onClick={onClear} aria-label={t("action.resetLabel", { label })}>{t("action.reset")}</button>
        )}
        <button type="button" className="button" onClick={onBrowse} aria-label={t("action.changeLabel", { label })}>{t("action.change")}</button>
      </div>
    </div>
  );
}
