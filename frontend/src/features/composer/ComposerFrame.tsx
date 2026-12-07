/** The same message frame and control row serve thread and built-in conversations. */
import { createContext, type ReactNode, useContext, useLayoutEffect, useRef, useState } from 'react';
import { useCompactControls } from '@/features/workbench/Narrow';
import { cx } from '@/ui/cx';

export function ComposerFrame({ children }: { children: ReactNode }) {
  return <div data-control-boundary className="flex flex-col gap-1 rounded-lg border border-control-border bg-surface p-2 focus-within:border-control-selected">{children}</div>;
}

/** The phone's two rows start where the row is narrower than the container size `sm` (24rem): the same width the row's `@max-sm/composer:` classes answer to. */
const PHONE_ROW_REM = 24;
const PhoneRowContext = createContext(false);
/** Whether the controls row stands in two rows of narrower controls: words that a row cuts in their middle follow it. */
export function useComposerPhone(): boolean { return useContext(PhoneRowContext); }

export function ComposerControlRow({ label, children }: { label: string; children: ReactNode }) {
  const compact = useCompactControls();
  const row = useRef<HTMLDivElement>(null);
  const [phone, setPhone] = useState(false);
  useLayoutEffect(() => {
    const element = row.current;
    if (element === null) return;
    const measure = () => {
      const width = element.clientWidth;
      // A renderer without layout (a test) is not a phone.
      setPhone(width > 0 && width < PHONE_ROW_REM * (Number.parseFloat(getComputedStyle(document.documentElement).fontSize) || 16));
    };
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const watch = new ResizeObserver(measure);
    watch.observe(element);
    return () => watch.disconnect();
  }, []);
  return <PhoneRowContext.Provider value={phone}><div ref={row} role="group" aria-label={label} className={cx('@container/composer flex min-w-0 flex-wrap items-center', compact ? 'gap-1' : 'gap-2')} data-composer-controls data-phone-row={phone ? '' : undefined}>{children}</div></PhoneRowContext.Provider>;
}
