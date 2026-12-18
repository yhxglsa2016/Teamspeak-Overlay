import type { ReactNode } from "react";
import type { StatusPillModel } from "./settingsModel";

export function StatusPill({ model }: { model: StatusPillModel }) {
  return (
    <span className={`settings-pill settings-pill--${model.tone}`}>
      <i className="settings-pill-dot" aria-hidden="true" />
      {model.label}
    </span>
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

export function SettingRow({
  title,
  description,
  children,
}: {
  title: string;
  description?: string;
  children: ReactNode;
}) {
  return (
    <div className="settings-row">
      <div className="settings-row-text">
        <div className="settings-row-title">{title}</div>
        {description && <div className="settings-row-desc">{description}</div>}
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
          {option.label}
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
