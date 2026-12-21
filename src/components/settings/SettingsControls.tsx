import { t, localize } from "../../i18n";
import { CircleHelp } from "lucide-react";
import { useEffect, useId, useRef, useState, type ReactNode } from "react";
import type { StatusPillModel } from "./settingsModel";

export function StatusPill({ model }: { model: StatusPillModel }) {
  return (
    <span className={`settings-pill settings-pill--${model.tone}`}>
      <i className="settings-pill-dot" aria-hidden="true" />
      {model.label}
    </span>
  );
}

export function SettingsTabs({ label, labels, children, onChange }: {
  label: string;
  labels: string[];
  children: (ReactNode | ((select: (index: number) => void) => ReactNode))[];
  onChange?: () => void;
}) {
  const id = useId();
  const [selected, setSelected] = useState(0);
  function select(index: number) {
    if (index === selected) return;
    onChange?.();
    setSelected(index);
    const button = document.getElementById(`${id}-tab-${index}`);
    button?.focus({ preventScroll: true });
    button?.closest(".settings-content")?.scrollTo(0, 0);
  }

  return (
    <>
      <div className="settings-tabs" role="tablist" aria-label={label}>
        {labels.map((name, index) => (
          <button key={index} type="button" role="tab" id={`${id}-tab-${index}`}
            aria-selected={selected === index} aria-controls={`${id}-panel-${index}`}
            tabIndex={selected === index ? 0 : -1}
            onClick={() => select(index)}
            onKeyDown={(event) => {
              const count = labels.length;
              const next = new Map([
                ["ArrowLeft", (index + count - 1) % count],
                ["ArrowRight", (index + 1) % count],
                ["Home", 0], ["End", count - 1],
              ]).get(event.key);
              if (next === undefined) return;
              event.preventDefault();
              select(next);
            }}>
            {name}
          </button>
        ))}
      </div>
      {labels.map((_, index) => (
        <div key={index} role="tabpanel" id={`${id}-panel-${index}`}
          aria-labelledby={`${id}-tab-${index}`} hidden={selected !== index}>
          {typeof children[index] === "function" ? children[index](select) : children[index]}
        </div>
      ))}
    </>
  );
}

export function SettingsCard({
  children,
  dashed = false,
  className = "",
}: {
  children: ReactNode;
  dashed?: boolean;
  className?: string;
}) {
  const classes = [
    "settings-card",
    dashed ? "settings-card--dashed" : "",
    className,
  ]
    .filter(Boolean)
    .join(" ");
  return <section className={classes}>{children}</section>;
}

export function SettingHelp({ title, children }: { title: string; children: ReactNode }) {
  const id = useId();
  const tip = useRef<HTMLSpanElement>(null);
  const pinned = useRef(false);
  const listeners = useRef<AbortController | null>(null);
  useEffect(() => () => listeners.current?.abort(), []);

  function show(button: HTMLButtonElement) {
    const bubble = tip.current;
    if (!bubble || bubble.matches(":popover-open")) return;
    bubble.showPopover();
    const rect = button.getBoundingClientRect();
    const left = Math.max(12, Math.min(rect.left - 12, innerWidth - bubble.offsetWidth - 12));
    const top = rect.bottom + bubble.offsetHeight + 12 <= innerHeight
      ? rect.bottom
      : Math.max(12, rect.top - bubble.offsetHeight);
    bubble.style.left = `${left}px`;
    bubble.style.top = `${top}px`;
    const { signal } = listeners.current = new AbortController();
    const dismiss = () => bubble.hidePopover();
    window.addEventListener("scroll", dismiss, { capture: true, signal });
    window.addEventListener("resize", dismiss, { signal });
  }

  return (
    <span className="settings-help" onMouseLeave={() => {
      if (!pinned.current) tip.current?.hidePopover();
    }}>
      <button type="button" aria-label={t("{0}说明", { 0: title })} aria-describedby={id}
        popoverTarget={id}
        onMouseEnter={(event) => show(event.currentTarget)}
        onFocus={(event) => {
          if (event.currentTarget.matches(":focus-visible")) show(event.currentTarget);
        }}
        onBlur={() => tip.current?.hidePopover()}
        onClick={(event) => {
          event.preventDefault();
          if (pinned.current) tip.current?.hidePopover();
          else {
            show(event.currentTarget);
            pinned.current = true;
          }
        }}>
        <CircleHelp size={15} strokeWidth={1.7} aria-hidden="true" />
      </button>
      <span ref={tip} id={id} role="tooltip" popover="auto" className="settings-help-tip"
        onBeforeToggle={(event) => {
          if (event.newState === "closed") {
            listeners.current?.abort();
            pinned.current = false;
          }
        }}>
        {children}
      </span>
    </span>
  );
}

export function SettingRow({
  title,
  description,
  status,
  children,
}: {
  title: string;
  description?: string;
  status?: string;
  children: ReactNode;
}) {
  return (
    <div className="settings-row">
      <div className="settings-row-text">
        <div className="settings-row-title">
          {title}
          {description && <SettingHelp title={title}>{description}</SettingHelp>}
        </div>
        {status && <div className="settings-row-desc">{status}</div>}
      </div>
      {children}
    </div>
  );
}

export function ToggleSwitch({
  checked,
  onChange,
  label,
  disabled = false,
}: {
  checked: boolean;
  onChange: (next: boolean) => void;
  label: string;
  disabled?: boolean;
}) {
  return (
    <button
      type="button"
      role="switch"
      className="settings-toggle"
      aria-checked={checked}
      aria-label={label}
      disabled={disabled}
      onClick={() => onChange(!checked)}
    />
  );
}

export function SegmentedControl<T extends string>({
  value,
  options,
  onChange,
  ariaLabel,
  disabled = false,
}: {
  value: T;
  options: readonly { value: T; label: string }[];
  onChange: (value: T) => void;
  ariaLabel: string;
  disabled?: boolean;
}) {
  return (
    <div className="settings-seg" role="group" aria-label={ariaLabel}>
      {options.map((option) => (
        <button
          key={option.value}
          type="button"
          className="settings-seg-btn"
          aria-pressed={option.value === value}
          disabled={disabled}
          onClick={() => onChange(option.value)}
        >
          {localize(option.label)}
        </button>
      ))}
    </div>
  );
}

export function RangeControl({
  min,
  max,
  step,
  value,
  onChange,
  ariaLabel,
  formatValue,
  disabled = false,
}: {
  min: number;
  max: number;
  step: number;
  value: number;
  onChange: (value: number) => void;
  ariaLabel: string;
  formatValue: (value: number) => string;
  disabled?: boolean;
}) {
  return (
    <div className="settings-range-wrap">
      <input
        type="range"
        className="settings-range"
        min={min}
        max={max}
        step={step}
        value={value}
        aria-label={ariaLabel}
        disabled={disabled}
        onChange={(event) => onChange(Number(event.currentTarget.value))}
      />
      <span className="settings-range-value">{formatValue(value)}</span>
    </div>
  );
}
