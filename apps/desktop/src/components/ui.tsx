import {
  cloneElement,
  isValidElement,
  useId,
  type ButtonHTMLAttributes,
  type ReactNode,
  type SelectHTMLAttributes,
} from 'react';
import { cva, type VariantProps } from 'class-variance-authority';
import { Check, ChevronDown, CircleAlert, CircleHelp } from 'lucide-react';
import type { ApiError } from '../types';
import { cn } from '../lib/utils';

type TipAlign = 'left' | 'center' | 'right';
type TipPlacement = 'bottom' | 'top';

export function InfoTip({
  text,
  label,
  align = 'left',
  placement = 'bottom',
  tipId,
}: {
  text: string;
  label: string;
  align?: TipAlign;
  placement?: TipPlacement;
  tipId?: string;
}) {
  const horizontal =
    align === 'right' ? 'right-0' : align === 'center' ? 'left-1/2 -translate-x-1/2' : 'left-0';
  const vertical = placement === 'top' ? 'bottom-full mb-2' : 'top-full mt-2';
  const arrowHorizontal = align === 'right' ? 'right-3' : align === 'center' ? 'left-1/2 -translate-x-1/2' : 'left-3';
  const arrowVertical = placement === 'top' ? '-bottom-1' : '-top-1';
  return (
    <span className="relative inline-flex shrink-0">
      <button
        type="button"
        aria-label={`About ${label}`}
        onClick={(event) => event.preventDefault()}
        className="group/tip inline-flex size-4 cursor-help items-center justify-center rounded-full text-muted-foreground outline-none transition-colors hover:bg-muted hover:text-foreground focus-visible:ring-[3px] focus-visible:ring-ring/30"
      >
        <CircleHelp className="size-3.5" aria-hidden="true" />
        <span
          id={tipId}
          role="tooltip"
          className={cn(
            'pointer-events-none absolute z-50 hidden w-72 whitespace-pre-line rounded-xl bg-popover px-3 py-1.5 text-left text-xs font-normal normal-case leading-relaxed tracking-normal text-popover-foreground shadow-lg ring-1 ring-foreground/10 group-hover/tip:block group-focus-visible/tip:block',
            vertical,
            horizontal,
          )}
        >
          <span
            aria-hidden="true"
            className={cn(
              'absolute size-2 rotate-45 rounded-[2px] bg-popover ring-1 ring-foreground/10',
              arrowHorizontal,
              arrowVertical,
            )}
          />
          <span className="relative">{text}</span>
        </span>
      </button>
    </span>
  );
}

export function Panel({
  title,
  tip,
  tipPlacement = 'bottom',
  children,
  actions,
  className,
  bodyClassName,
}: {
  title: string;
  tip?: string;
  tipPlacement?: TipPlacement;
  children: ReactNode;
  actions?: ReactNode;
  className?: string;
  bodyClassName?: string;
}) {
  return (
    <section
      className={cn(
        'rounded-3xl bg-card text-card-foreground shadow-sm ring-1 ring-foreground/10',
        className,
      )}
    >
      <div className="flex items-center justify-between gap-3 px-5 pt-4">
        <div className="flex min-w-0 items-center gap-1.5">
          <h2 className="truncate text-base font-medium tracking-tight text-foreground">{title}</h2>
          {tip ? <InfoTip text={tip} label={title} placement={tipPlacement} /> : null}
        </div>
        {actions}
      </div>
      <div className={cn('px-5 pt-3 pb-5', bodyClassName)}>{children}</div>
    </section>
  );
}

export function Field({
  label,
  hint,
  tip,
  align = 'left',
  placement = 'bottom',
  children,
}: {
  label: string;
  hint?: string;
  tip?: string;
  align?: TipAlign;
  placement?: TipPlacement;
  children: ReactNode;
}) {
  const id = useId();
  const tipId = `${id}-tip`;
  const control = isValidElement<Record<string, unknown>>(children)
    ? cloneElement(children, { id, 'aria-describedby': tip ? tipId : undefined })
    : children;
  return (
    <div className="block text-sm">
      <div className="mb-1.5 flex items-center gap-1.5">
        <label htmlFor={id} className="text-sm leading-none font-medium text-foreground">
          {label}
        </label>
        {tip ? <InfoTip text={tip} label={label} align={align} placement={placement} tipId={tipId} /> : null}
      </div>
      {control}
      {hint ? <p className="mt-1.5 text-xs leading-relaxed text-muted-foreground">{hint}</p> : null}
    </div>
  );
}

export function CheckboxRow({
  checked,
  onChange,
  label,
  tip,
  disabled,
}: {
  checked: boolean;
  onChange: (checked: boolean) => void;
  label: string;
  tip?: string;
  disabled?: boolean;
}) {
  const id = useId();
  const tipId = `${id}-tip`;
  return (
    <div className="flex items-start gap-2.5 text-sm text-foreground">
      <span className="relative mt-0.5 flex size-4 shrink-0 items-center justify-center rounded-[5px] bg-input text-primary-foreground transition-shadow has-[:checked]:bg-primary has-[:focus-visible]:ring-[3px] has-[:focus-visible]:ring-ring/30 has-[:disabled]:opacity-50">
        <input
          id={id}
          type="checkbox"
          checked={checked}
          disabled={disabled}
          aria-describedby={tip ? tipId : undefined}
          onChange={(e) => onChange(e.target.checked)}
          className="peer absolute inset-0 size-full cursor-pointer appearance-none rounded-[5px] outline-none disabled:cursor-not-allowed"
        />
        <Check
          aria-hidden="true"
          strokeWidth={3}
          className="pointer-events-none size-3.5 opacity-0 transition-opacity peer-checked:opacity-100"
        />
      </span>
      <span className="flex items-center gap-1.5 leading-5">
        <label htmlFor={id} className="cursor-pointer select-none leading-none font-medium">
          {label}
        </label>
        {tip ? <InfoTip text={tip} label={label} tipId={tipId} /> : null}
      </span>
    </div>
  );
}

export const inputClass =
  'h-8 w-full min-w-0 rounded-2xl border border-transparent bg-input/50 px-2.5 py-1 text-sm text-foreground transition-[color,box-shadow,background-color] duration-200 outline-none selection:bg-primary selection:text-primary-foreground placeholder:text-muted-foreground hover:bg-input/70 focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/30 disabled:cursor-not-allowed disabled:opacity-50 aria-invalid:border-destructive';

export function NativeSelect({
  className,
  ...props
}: SelectHTMLAttributes<HTMLSelectElement>) {
  return (
    <div className={cn('relative has-[:disabled]:opacity-50', className)}>
      <select
        className={cn(inputClass, 'appearance-none pr-8 pl-2.5 hover:bg-input/70 disabled:opacity-100')}
        {...props}
      />
      <ChevronDown
        aria-hidden="true"
        className="pointer-events-none absolute top-1/2 right-2.5 size-4 -translate-y-1/2 text-muted-foreground"
      />
    </div>
  );
}

const buttonVariants = cva(
  "inline-flex shrink-0 items-center justify-center gap-1.5 whitespace-nowrap rounded-2xl border border-transparent bg-clip-padding text-sm font-medium outline-none transition-[color,background-color,border-color,box-shadow] duration-200 active:translate-y-px focus-visible:border-ring focus-visible:ring-[3px] focus-visible:ring-ring/30 disabled:pointer-events-none disabled:opacity-45 [&_svg]:pointer-events-none [&_svg]:shrink-0 [&_svg:not([class*='size-'])]:size-4",
  {
    variants: {
      variant: {
        primary: 'bg-primary text-primary-foreground hover:bg-primary/85',
        secondary: 'bg-secondary text-secondary-foreground hover:bg-secondary/80',
        outline: 'border-border bg-transparent text-foreground hover:bg-muted/60',
        ghost: 'text-muted-foreground hover:bg-muted hover:text-foreground',
        danger: 'bg-destructive/10 text-destructive hover:bg-destructive/20 focus-visible:border-destructive/40 focus-visible:ring-destructive/20',
      },
      size: {
        default: 'h-8 px-3.5 has-[>svg]:px-3',
        sm: "h-7 rounded-xl px-3 text-xs has-[>svg]:px-2.5 [&_svg:not([class*='size-'])]:size-3.5",
        icon: 'size-8 p-0',
        'icon-sm': 'size-7 rounded-xl p-0',
      },
    },
    defaultVariants: {
      variant: 'primary',
      size: 'default',
    },
  },
);

export interface ButtonProps
  extends ButtonHTMLAttributes<HTMLButtonElement>,
    VariantProps<typeof buttonVariants> {}

export function Button({ className, variant, size, type = 'button', ...props }: ButtonProps) {
  return <button type={type} className={cn(buttonVariants({ variant, size }), className)} {...props} />;
}

const noticeTones = {
  amber: 'bg-amber-400/10 text-amber-300 ring-amber-400/20',
  red: 'bg-destructive/10 text-destructive ring-destructive/20',
  muted: 'bg-muted/40 text-muted-foreground ring-border/70',
};

export function Notice({
  children,
  tone = 'amber',
  className,
}: {
  children: ReactNode;
  tone?: keyof typeof noticeTones;
  className?: string;
}) {
  return (
    <div
      role="note"
      className={cn(
        'flex items-start gap-2.5 rounded-2xl px-4 py-3 text-sm ring-1 ring-inset',
        noticeTones[tone],
        className,
      )}
    >
      {tone !== 'muted' ? <CircleAlert aria-hidden="true" className="mt-0.5 size-4 shrink-0" /> : null}
      <div className="min-w-0 flex-1 leading-relaxed">{children}</div>
    </div>
  );
}

export function ErrorBox({ error }: { error: ApiError | null }) {
  if (!error) return null;
  return (
    <div
      role="alert"
      className="flex items-start gap-2.5 rounded-2xl bg-destructive/10 px-4 py-3 text-sm text-destructive ring-1 ring-inset ring-destructive/20"
    >
      <CircleAlert aria-hidden="true" className="mt-0.5 size-4 shrink-0" />
      <div className="min-w-0">
        <div className="font-medium">
          {error.code ? `${error.code}: ` : ''}
          {error.message}
        </div>
        {error.recovery ? <div className="mt-1 text-destructive/80">{error.recovery}</div> : null}
      </div>
    </div>
  );
}

const badgeVariants = cva(
  'inline-flex h-5 shrink-0 items-center rounded-2xl border border-transparent px-2 py-0.5 text-xs font-medium capitalize ring-1 ring-inset',
  {
    variants: {
      tone: {
        gray: 'bg-secondary text-secondary-foreground ring-border/60',
        green: 'bg-primary/15 text-primary ring-primary/20',
        red: 'bg-destructive/10 text-destructive ring-destructive/20',
        amber: 'bg-amber-400/10 text-amber-300 ring-amber-400/20',
        blue: 'bg-sky-400/10 text-sky-300 ring-sky-400/20',
      },
    },
    defaultVariants: {
      tone: 'gray',
    },
  },
);

export function Badge({
  text,
  tone = 'gray',
  title,
}: {
  text: string;
  tone?: 'gray' | 'green' | 'red' | 'amber' | 'blue';
  title?: string;
}) {
  return (
    <span title={title} className={badgeVariants({ tone })}>
      {text}
    </span>
  );
}

export function EmptyState({
  icon,
  children,
}: {
  icon?: ReactNode;
  children: ReactNode;
}) {
  return (
    <div className="flex flex-col items-center justify-center gap-2 rounded-3xl border border-dashed border-border/80 bg-muted/20 px-4 py-9 text-center text-sm text-muted-foreground">
      {icon ? <div className="text-muted-foreground/70 [&>svg]:size-5">{icon}</div> : null}
      <div>{children}</div>
    </div>
  );
}

export function JsonBlock({ value }: { value: unknown }) {
  if (value === null || value === undefined) return null;
  return (
    <pre className="max-h-80 overflow-auto rounded-2xl bg-background/60 p-3 font-mono text-xs leading-relaxed text-muted-foreground ring-1 ring-inset ring-border/70">
      {JSON.stringify(value, null, 2)}
    </pre>
  );
}
