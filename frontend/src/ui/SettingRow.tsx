/** A compact setting with its supplied description, value and source.
 *
 * The description is read whole where the row has room: it wraps. Where it would take more than three lines it is cut there, and a link
 * under it reads the rest.
 */
import { type ReactNode, useId, useLayoutEffect, useRef, useState } from 'react';
import { useTranslation } from 'react-i18next';
import { cx } from '@/ui/cx';
import { linkButtonClasses } from '@/ui/link';
import { Tooltip } from '@/ui/Tooltip';

export interface SettingRowProps {
  name: string;
  value: ReactNode;
  /** An explanation retained for both editable and read-only values. */
  description?: ReactNode;
  /** Supplementary information only: never repeat the visible description. */
  help?: ReactNode;
  /** The actual source; permission explanations belong once above a collection. */
  reason?: ReactNode;
  /** Native applicability, beside the source or opened directly in this row. */
  reach?: ReactNode;
  actions?: ReactNode;
  /** Pending/refusal/draft feedback; never the definition's ordinary description. */
  status?: ReactNode;
  /** Secondary metadata, rendered only after the person asks for it. */
  details?: ReactNode;
  /** A draft editor may retain its children while its disclosure is closed. */
  detailsVisible?: boolean;
  settingKey?: string;
  readOnly?: boolean;
  /** A page whose section already supplies the inset can align rows to that section. */
  inset?: boolean;
  as?: 'li' | 'div';
  className?: string;
}

/** The words of a setting under its name: whole while they fit three lines (`line-clamp-3`), and cut there, with a link to read the rest, when they do not. */
function Description({ description }: { description: ReactNode }) {
  const { t } = useTranslation();
  const hasText = typeof description === 'string' && description.trim() !== '';
  const box = useRef<HTMLDivElement>(null);
  const id = useId();
  const [whole, setWhole] = useState(false);
  const [cut, setCut] = useState(false);
  // Whether the words are longer than their lines is read as the row's room changes; once the rest is shown the row keeps its link to hide it.
  useLayoutEffect(() => {
    const line = box.current?.querySelector<HTMLElement>('[data-setting-description]');
    if (line === null || line === undefined || whole) return;
    const measure = () => setCut(line.scrollHeight > line.clientHeight + 1);
    measure();
    if (typeof ResizeObserver === 'undefined') return;
    const watch = new ResizeObserver(measure);
    watch.observe(line);
    return () => watch.disconnect();
  }, [description, whole]);
  const line = <div id={id} data-setting-description tabIndex={hasText ? 0 : undefined}
    className={cx('focus-inset rounded-sm text-sm wrap-anywhere text-text-muted', !whole && 'line-clamp-3')}>{description}</div>;
  return <div ref={box} className="min-w-0">
    {hasText ? <Tooltip content={description}>{line}</Tooltip> : line}
    {(cut || whole) && <button type="button" aria-expanded={whole} aria-controls={id} onClick={() => setWhole(!whole)}
      className={cx(linkButtonClasses, 'focus-inset flex min-h-6 w-fit items-center text-sm')}>{t(whole ? 'ui.preview.showLess' : 'ui.preview.showAll')}</button>}
  </div>;
}

export function SettingRow({ name, value, description, help, reason, reach, actions, status, details, detailsVisible = true, settingKey, readOnly = false, inset = true, as: Tag = 'li', className }: SettingRowProps) {
  return <Tag data-setting={settingKey} data-setting-row data-setting-readonly={readOnly || undefined} tabIndex={-1}
    className={cx('@container flex min-w-0 flex-wrap items-start gap-x-4 gap-y-1', inset && 'px-3', readOnly ? 'py-1.5' : 'py-2', className)}>
    <div className="min-w-0 flex-1 basis-[min(100%,16rem)]">
      <div className="flex min-h-(--control-md) min-w-0 items-start gap-1"><span className="font-medium leading-(--control-md) wrap-anywhere text-text">{name}</span>{help !== undefined && <span className="flex min-h-(--control-md) shrink-0 items-center">{help}</span>}{actions !== undefined && <span className="flex min-h-(--control-md) shrink-0 items-center gap-1">{actions}</span>}</div>
      {description !== undefined && <Description description={description} />}
    </div>
    <div className="flex min-w-0 max-w-full flex-1 basis-[min(100%,14rem)] flex-wrap items-start justify-start gap-2 @min-[31rem]:justify-end">
      <div className={cx('flex min-w-0 max-w-full gap-1', readOnly ? 'flex-row flex-wrap items-baseline' : 'flex-col items-start')}><div className="min-w-0 max-w-full text-sm text-text">{value}</div>
        {reason !== undefined && <>{readOnly && <span aria-hidden className="text-text-muted">·</span>}<div className="flex min-w-0 flex-wrap items-center gap-1 text-xs text-text-muted">{reason}</div></>}{reach}</div>
    </div>
    {details !== undefined && <div hidden={!detailsVisible} className="min-w-0 basis-full">{details}</div>}
    {status !== undefined && <div className="min-w-0 basis-full">{status}</div>}
  </Tag>;
}
