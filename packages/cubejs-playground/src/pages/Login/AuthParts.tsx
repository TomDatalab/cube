import { ReactNode, useEffect, useRef, useState } from 'react';
import { ArrowLeft, CircleAlert, Eye, EyeOff } from 'lucide-react';

import { Alert, AlertDescription } from '@/components/ui/alert';
import { Button } from '@/components/ui/button';
import { Input } from '@/components/ui/input';
import { AuthOptions, codeDigits } from '../../shared/accounts';
import { AUTH_TOKENS } from '../../theme/auth-tokens';
import { PROVIDER_ICONS } from './providerIcons';

// The page every sign-in, sign-up and onboarding screen sits on: the dotted
// background of the design,
// the Cube logo over a 400px card, the links under it.
export function AuthShell({ options, children }: { options: AuthOptions; children: ReactNode }) {
  return (
    <div
      data-auth-shell=""
      // dark whatever the theme: shadcn's `dark:` variants follow this
      data-theme="dark"
      className="tw:relative tw:flex tw:min-h-screen tw:flex-col tw:items-center tw:justify-center tw:gap-6 tw:p-4"
      style={{
        ...(AUTH_TOKENS as any),
        backgroundColor: 'var(--background)',
        // The Figma's own background: a field of dots, dimmer in patches.
        backgroundImage: "url('./auth-background.png')",
        backgroundSize: 'cover',
        backgroundPosition: 'center',
        color: 'var(--foreground)',
      }}
    >
      <img src="./cube-logo-bossa.svg" className="tw:h-7 tw:w-auto" alt="Cube" />
      <div className="tw:w-full tw:max-w-[400px]">
        {children}
        {(options.termsUrl || options.privacyUrl) && (
          <footer className="tw:text-muted-foreground tw:mt-4 tw:flex tw:items-center tw:justify-end tw:gap-4 tw:px-1 tw:text-xs">
            {options.termsUrl && (
              <a className="tw:hover:text-foreground" href={options.termsUrl} target="_blank" rel="noreferrer">Terms</a>
            )}
            {options.privacyUrl && (
              <a className="tw:hover:text-foreground" href={options.privacyUrl} target="_blank" rel="noreferrer">Privacy</a>
            )}
          </footer>
        )}
      </div>
    </div>
  );
}

// The card: a title, an optional line under it and a way back.
export function AuthCard({
  title, subtitle, onBack, children, footer,
}: {
  title: string;
  subtitle?: ReactNode;
  onBack?: () => void;
  children: ReactNode;
  footer?: ReactNode;
}) {
  return (
    <div
      data-slot="auth-card"
      className="tw:bg-card tw:text-card-foreground tw:overflow-hidden tw:rounded-[14px] tw:border"
      style={{ borderColor: 'var(--auth-edge)', boxShadow: '0 8px 24px var(--auth-shadow)' }}
    >
      <div className="tw:flex tw:flex-col tw:gap-5 tw:p-6">
        <div className="tw:relative tw:flex tw:flex-col tw:items-center tw:gap-1 tw:text-center">
          {onBack && (
            <button
              type="button"
              aria-label="Back"
              onClick={onBack}
              className="tw:text-muted-foreground tw:hover:text-foreground tw:absolute tw:top-1 tw:left-0 tw:cursor-pointer tw:border-0 tw:bg-transparent tw:p-0"
            >
              <ArrowLeft className="tw:size-4" />
            </button>
          )}
          <h1 className="tw:m-0 tw:px-6 tw:text-2xl tw:leading-8 tw:font-bold" style={{ color: 'var(--foreground)' }}>{title}</h1>
          {subtitle && <p className="tw:text-muted-foreground tw:m-0 tw:text-sm">{subtitle}</p>}
        </div>
        {children}
      </div>
      {footer && (
        <div
          className="tw:flex tw:flex-col tw:gap-2 tw:border-t tw:p-6"
          style={{ background: 'var(--auth-footer)' }}
        >
          {footer}
        </div>
      )}
    </div>
  );
}

export function FormError({ message }: { message: string | null }) {
  if (!message) {
    return null;
  }
  return (
    <Alert variant="destructive">
      <CircleAlert />
      <AlertDescription>{message}</AlertDescription>
    </Alert>
  );
}

export function FieldError({ message }: { message?: string | null }) {
  return message ? <p className="tw:text-destructive tw:m-0 tw:text-sm">{message}</p> : null;
}

export function PasswordInput({
  id, value, onChange, autoComplete, invalid, autoFocus,
}: {
  id: string;
  value: string;
  onChange: (value: string) => void;
  autoComplete: string;
  invalid?: boolean;
  autoFocus?: boolean;
}) {
  const [shown, setShown] = useState(false);
  return (
    <div className="tw:relative">
      <Input
        id={id}
        type={shown ? 'text' : 'password'}
        autoComplete={autoComplete}
        autoFocus={autoFocus}
        className="tw:pr-9"
        value={value}
        aria-invalid={invalid}
        onChange={(e) => onChange(e.target.value)}
      />
      <button
        type="button"
        data-slot="password-toggle"
        className="tw:text-muted-foreground tw:hover:text-foreground tw:absolute tw:inset-y-0 tw:right-0 tw:flex tw:w-9 tw:cursor-pointer tw:items-center tw:justify-center"
        aria-label={shown ? 'Hide password' : 'Show password'}
        onClick={() => setShown((s) => !s)}
      >
        {shown ? <EyeOff className="tw:size-4" /> : <Eye className="tw:size-4" />}
      </button>
    </div>
  );
}

// Six one-digit boxes in three pairs. Typing moves on, Backspace moves back,
// a paste fills them all; `onComplete` runs once the sixth digit is in.
export function OtpInput({
  value, onChange, onComplete, invalid, disabled,
}: {
  value: string;
  onChange: (value: string) => void;
  onComplete: (code: string) => void;
  invalid?: boolean;
  disabled?: boolean;
}) {
  const boxes = useRef<(HTMLInputElement | null)[]>([]);
  useEffect(() => {
    boxes.current[Math.min(value.length, 5)]?.focus();
  }, []);

  function set(next: string) {
    const code = codeDigits(next);
    onChange(code);
    boxes.current[Math.min(code.length, 5)]?.focus();
    if (code.length === 6) {
      onComplete(code);
    }
  }

  const box = (i: number) => (
    <input
      key={i}
      ref={(el) => {
        boxes.current[i] = el;
      }}
      data-slot="otp-slot"
      inputMode="numeric"
      autoComplete={i === 0 ? 'one-time-code' : 'off'}
      aria-label={`Digit ${i + 1}`}
      disabled={disabled}
      aria-invalid={invalid}
      maxLength={6}
      value={value[i] ?? ''}
      onFocus={(e) => e.target.select()}
      onChange={(e) => {
        const typed = codeDigits(e.target.value);
        if (typed.length > 1) {
          set(value.slice(0, i) + typed);
        } else {
          set(value.slice(0, i) + typed + value.slice(i + 1));
        }
      }}
      onKeyDown={(e) => {
        if (e.key === 'Backspace' && !value[i] && i > 0) {
          e.preventDefault();
          set(value.slice(0, i - 1));
        } else if (e.key === 'ArrowLeft' && i > 0) {
          boxes.current[i - 1]?.focus();
        } else if (e.key === 'ArrowRight' && i < 5) {
          boxes.current[i + 1]?.focus();
        }
      }}
      onPaste={(e) => {
        e.preventDefault();
        set(e.clipboardData.getData('text'));
      }}
      className="tw:bg-background tw:h-11 tw:w-10 tw:border tw:text-center tw:text-lg tw:outline-none tw:focus-visible:ring-2 tw:focus-visible:ring-ring tw:aria-invalid:border-destructive"
      style={{ color: 'var(--foreground)' }}
    />
  );

  return (
    <div className="tw:flex tw:items-center tw:justify-center tw:gap-2" role="group" aria-label="Verification code">
      {[0, 2, 4].map((start, n) => (
        <div key={start} className="tw:flex tw:items-center tw:gap-2">
          {n > 0 && <span className="tw:text-muted-foreground">–</span>}
          <div className="tw:flex tw:[&>input:first-child]:rounded-l-md tw:[&>input:last-child]:rounded-r-md tw:[&>input+input]:border-l-0">
            {box(start)}
            {box(start + 1)}
          </div>
        </div>
      ))}
    </div>
  );
}

export function ProviderButtons({
  options, verb, onPick,
}: {
  options: AuthOptions;
  verb: string;
  onPick: (provider: string) => void;
}) {
  if (options.providers.length === 0) {
    return null;
  }
  return (
    <>
      {options.providers.map((p) => (
        <Button key={p.id} type="button" variant="outline" className="tw:w-full" onClick={() => onPick(p.id)}>
          {PROVIDER_ICONS[p.id]}
          {verb}
          {' '}
          {p.label}
        </Button>
      ))}
    </>
  );
}
