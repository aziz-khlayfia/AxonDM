import { RefObject } from "react";
import { Search, X } from "lucide-react";
import { t } from "../i18n";

type SearchBoxProps = {
  inputRef: RefObject<HTMLInputElement>;
  value: string;
  onChange: (value: string) => void;
  label: string;
  shortcut: string;
};

export function SearchBox({ inputRef, value, onChange, label, shortcut }: SearchBoxProps) {
  const clear = () => {
    onChange("");
    inputRef.current?.focus();
  };
  return (
    <div className="search" onMouseDown={(event) => {
      // The whole box works like the field, also its icon and its edges.
      if (event.target instanceof Element && !event.target.closest("input, button")) {
        event.preventDefault();
        inputRef.current?.focus();
      }
    }}>
      <Search />
      <input
        ref={inputRef}
        type="text"
        role="searchbox"
        aria-label={label}
        placeholder={label}
        autoComplete="off"
        spellCheck={false}
        value={value}
        onChange={(event) => onChange(event.target.value)}
        onKeyDown={(event) => {
          if (event.key !== "Escape") return;
          event.stopPropagation();
          if (value) onChange("");
          else event.currentTarget.blur();
        }}
      />
      {value ? <button type="button" aria-label={t("toolbar.clearSearch")} title={t("toolbar.clearSearch")} onClick={clear}><X /></button> : <kbd aria-hidden="true">{shortcut}</kbd>}
    </div>
  );
}
