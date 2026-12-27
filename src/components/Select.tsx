import { KeyboardEvent, useEffect, useId, useLayoutEffect, useRef, useState } from "react";
import { createPortal } from "react-dom";
import { Check, ChevronDown } from "lucide-react";
import { isRtl } from "../i18n";

export type Choice<T> = { value: T; label: string };

type SelectProps<T> = {
  value: T;
  options: Array<Choice<T>>;
  onChange: (value: T) => void;
  /** Leave out when a surrounding label already names the control. */
  label?: string;
};

type Position = { left: number; minWidth: number; maxHeight: number; top?: number; bottom?: number };

const GAP = 4;
const EDGE = 8;

/** Under the button, or above it when there is more room, and never outside the window. */
function place(button: HTMLElement, wanted: number, width: number): Position {
  const box = button.getBoundingClientRect();
  const below = window.innerHeight - box.bottom - GAP - EDGE;
  const above = box.top - GAP - EDGE;
  // Both begin at the same edge: the right one in right-to-left languages.
  const listWidth = Math.max(width, box.width);
  const start = isRtl() ? box.right - listWidth : box.left;
  const opensDown = below >= wanted || below >= above;
  return {
    left: Math.max(EDGE, Math.min(start, window.innerWidth - listWidth - EDGE)),
    minWidth: box.width,
    maxHeight: Math.min(320, opensDown ? below : above),
    ...(opensDown ? { top: box.bottom + GAP } : { bottom: window.innerHeight - box.top + GAP }),
  };
}

/**
 * A list that looks the same on every system, because the browser engine draws no part of it.
 * Focus stays on the button, as with a native select.
 */
export function Select<T extends string | number>({ value, options, onChange, label }: SelectProps<T>) {
  const id = useId();
  const button = useRef<HTMLButtonElement>(null);
  const list = useRef<HTMLUListElement>(null);
  const typed = useRef({ text: "", at: 0 });
  const [active, setActive] = useState<number | null>(null);
  const [position, setPosition] = useState<Position | null>(null);
  const open = active !== null;
  const selected = options.findIndex((option) => option.value === value);

  const show = () => setActive(Math.max(0, selected));
  const close = () => setActive(null);
  const choose = (index: number) => {
    close();
    if (options[index] && index !== selected) onChange(options[index].value);
  };

  useLayoutEffect(() => {
    if (!open || !button.current || !list.current) return setPosition(null);
    setPosition(place(button.current, list.current.scrollHeight + 2, list.current.offsetWidth));
  }, [open, options.length]);

  useLayoutEffect(() => {
    if (open) list.current?.children[active]?.scrollIntoView({ block: "nearest" });
  }, [open, active, position]);

  useEffect(() => {
    if (!open) return;
    const outside = (event: Event) => {
      const target = event.target as Node | null;
      const area = button.current?.closest("label") ?? button.current;
      if (!list.current?.contains(target) && (event.type === "scroll" || !area?.contains(target))) close();
    };
    window.addEventListener("pointerdown", outside, true);
    window.addEventListener("scroll", outside, true);
    window.addEventListener("resize", close);
    window.addEventListener("blur", close);
    return () => {
      window.removeEventListener("pointerdown", outside, true);
      window.removeEventListener("scroll", outside, true);
      window.removeEventListener("resize", close);
      window.removeEventListener("blur", close);
    };
  }, [open]);

  /** Jump to the next option that starts with the typed letters. */
  function find(letter: string) {
    const now = Date.now();
    const text = now - typed.current.at < 700 ? typed.current.text + letter : letter;
    typed.current = { text, at: now };
    const start = (active ?? selected) + (text.length === 1 ? 1 : 0);
    const order = options.map((_, index) => (index + Math.max(0, start)) % options.length);
    const match = order.find((index) => options[index].label.toLowerCase().startsWith(text));
    if (match !== undefined) setActive(match);
  }

  function onKeyDown(event: KeyboardEvent) {
    const { key } = event;
    if (event.ctrlKey || event.metaKey) return;
    const last = options.length - 1;
    const searching = key === " " && Date.now() - typed.current.at < 700;
    if (key.length === 1 && (key !== " " || searching)) find(key.toLowerCase());
    else if (!open && ["ArrowDown", "ArrowUp", "Enter", " "].includes(key)) show();
    else if (!open) return;
    else if (key === "ArrowDown") setActive(Math.min(last, active + 1));
    else if (key === "ArrowUp") setActive(Math.max(0, active - 1));
    else if (key === "Home") setActive(0);
    else if (key === "End") setActive(last);
    else if (key === "Enter" || key === " ") choose(active);
    else if (key === "Escape") close();
    else if (key === "Tab") return choose(active);
    else return;
    // An open list keeps Escape from also closing the dialog around it.
    event.preventDefault();
    event.stopPropagation();
  }

  return (
    <>
      <button
        ref={button}
        type="button"
        role="combobox"
        className="select"
        aria-label={label}
        aria-haspopup="listbox"
        aria-expanded={open}
        aria-controls={open ? `${id}list` : undefined}
        aria-activedescendant={open ? `${id}${active}` : undefined}
        onClick={() => (open ? close() : show())}
        onKeyDown={onKeyDown}
        onBlur={close}
      >
        <span>{options[selected]?.label}</span>
        <ChevronDown />
      </button>
      {open && createPortal(
        <ul
          ref={list}
          id={`${id}list`}
          role="listbox"
          aria-label={label}
          className="select-list"
          style={position ?? { visibility: "hidden" }}
          // Keeps the focus, and with it the keyboard, on the button.
          onMouseDown={(event) => event.preventDefault()}
        >
          {options.map((option, index) => (
            <li
              key={option.value}
              id={`${id}${index}`}
              role="option"
              aria-selected={index === selected}
              data-active={index === active || undefined}
              onPointerMove={() => index !== active && setActive(index)}
              onClick={() => choose(index)}
            >
              <span>{option.label}</span>
              {index === selected && <Check />}
            </li>
          ))}
        </ul>,
        // A modal dialog covers everything outside of it.
        button.current?.closest("dialog") ?? document.body,
      )}
    </>
  );
}

/** Two to four short choices that are all visible at once. */
export function Segmented<T extends string>({ value, options, onChange, label }: SelectProps<T> & { label: string }) {
  const name = useId();
  return (
    <div className="segmented" role="radiogroup" aria-label={label}>
      {options.map((option) => (
        <label key={option.value}>
          <input type="radio" name={name} checked={option.value === value} onChange={() => onChange(option.value)} />
          <span>{option.label}</span>
        </label>
      ))}
    </div>
  );
}
