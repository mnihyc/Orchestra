/** The same message frame and control row serve thread and built-in conversations. */
import type { ReactNode } from 'react';
import { useCompactControls } from '@/features/workbench/Narrow';
import { cx } from '@/ui/cx';

export function ComposerFrame({ children }: { children: ReactNode }) {
  return <div data-control-boundary className="flex flex-col gap-1 rounded-lg border border-control-border bg-surface p-2 focus-within:border-control-selected">{children}</div>;
}
/** The row of controls. Its box is the container the narrow layout is asked of (`@max-sm/composer`), and what a narrow row does to itself (not wrapping) is the inner box's, since a container cannot be styled by its own query. */
export function ComposerControlRow({ label, children, className }: { label: string; children: ReactNode; className?: string | undefined }) {
  const compact = useCompactControls();
  return <div className="@container/composer min-w-0"><div role="group" aria-label={label} className={cx('flex min-w-0 flex-wrap items-center', compact ? 'gap-1' : 'gap-2', className)} data-composer-controls>{children}</div></div>;
}
