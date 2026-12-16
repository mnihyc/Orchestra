/** Shared Tabs component (navigation); primitives are wrapped here.
 *
 * Several panels of one thing, one of which is in view: the tabs of a topic, the sections of an org.
 * The tabs are a row of names with a line under the one that is chosen, the arrow keys go from one to
 * the next, and the panel under them is named by the tab that opened it. What is chosen is the
 * caller's to keep, so that it can live in the address and a link can name it. Where the row is
 * wider than its room, its names wrap onto the next row so every destination stays in view: no tab
 * waits behind a menu. A row of many names (`strip`) stays one row instead, as the section lists
 * of the settings do: it scrolls sideways, and the chosen name is kept in view.
 * Arrow keys include every enabled tab, and long names wrap inside the room the page leaves.
 */
import { Tabs as Primitive } from 'radix-ui';
import { type KeyboardEvent, type ReactNode, useEffect, useRef } from 'react';

import { Badge } from '@/ui/Badge';
import { cx } from '@/ui/cx';
import { ContentBoundary } from '@/ui/ContentBoundary';
import { deviceChoiceOf, offeredDeviceChoice } from '@/lib/viewChoiceFacts';
import { DeviceChoiceFacts } from '@/ui/DeviceChoiceFacts';

export interface TabDefinition<Value extends string> {
  value: Value;
  label: ReactNode;
  /** A complex label can supply its plain accessible name explicitly. */
  menuLabel?: string;
  icon?: ReactNode;
  /** A number beside the name: how many things the panel holds. */
  count?: number | undefined;
  disabled?: boolean;
  /** What the panel shows. It is drawn only while its tab is the chosen one. */
  panel: ReactNode;
  /** A section layout owns its inner content boundaries so its navigation stays outside them. */
  panelBoundary?: boolean | undefined;
}

export interface TabsProps<Value extends string> {
  /** A page may put this same tab list on its section heading while retaining the tab-panel relationship. */
  frame?: ((navigation:ReactNode,panels:ReactNode)=>ReactNode) | undefined;
  /** What the row of tabs is of, for a screen reader. */
  label: string;
  value: Value;
  onValueChange: (value: Value) => void;
  /** Another visible area can own the choices while this panel keeps its state and identity. */
  navigation?: boolean;
  tabs: readonly TabDefinition<Value>[];
  className?: string;
  /** The names stay on one row that scrolls sideways where they are wider than their room, rather than wrapping onto more rows. */
  strip?: boolean;
  /** Classes of the row of tabs, where it needs room at its ends. */
  listClassName?: string;
  /** Classes of the panel. */
  panelClassName?: string;
}

// The names stand 16 px apart (8 px on each side of a name, the line under the chosen one as wide as the name): a
// topic's seven tabs then fit one row of the pane left between both side areas at 1440 px, about 640 px, where 12 px
// a side took a second row for the last of them.
const TAB_TRIGGER = 'focus-inset relative inline-flex min-h-(--control-md) min-w-0 max-w-full items-center gap-2 px-2 py-1 text-base font-medium transition-colors';

export function Tabs<Value extends string>({
  label, value, onValueChange, tabs, navigation = true, strip: oneRow = false, className, listClassName, panelClassName,frame,
}: TabsProps<Value>) {
  const list = useRef<HTMLDivElement>(null);
  // The chosen name is brought wholly into a strip that scrolls, and nothing around it is moved.
  useEffect(() => {
    const row = list.current;
    if (!oneRow || row === null || row.scrollWidth <= row.clientWidth || typeof row.scrollTo !== 'function') return;
    const tab = Array.from(row.querySelectorAll<HTMLElement>('[data-tab-value]')).find((item) => item.dataset.tabValue === value);
    if (tab === undefined) return;
    const bounds = row.getBoundingClientRect(), box = tab.getBoundingClientRect();
    if (box.left < bounds.left) row.scrollTo({ left: row.scrollLeft + box.left - bounds.left });
    else if (box.right > bounds.right) row.scrollTo({ left: row.scrollLeft + box.right - bounds.right });
  }, [oneRow, value]);
  const receipt = deviceChoiceOf(onValueChange);
  const selected = tabs.find((tab) => tab.value === value), saved = tabs.find((tab) => tab.value === receipt?.saved);
  const observation = receipt === undefined ? undefined : offeredDeviceChoice(receipt, value, tabs.map((option) => option.value));
  const choose = (next: Value) => {
    onValueChange(next);
    requestAnimationFrame(() => {
      const strip = list.current; if (strip === null) return;
      const tab = Array.from(strip.querySelectorAll<HTMLElement>('[data-tab-value]')).find((item) => item.dataset.tabValue === next);
      if (tab !== undefined) tab.focus({ preventScroll: true });
    });
  };
  // The arrows, Home and End go through every enabled tab and choose it, the focus going with the choice. Each tab handles
  // them before the primitive's own roving focus, so a choice that draws the page again keeps the focus on its tab.
  const onTabKey = (event: KeyboardEvent<HTMLButtonElement>) => {
    if (event.defaultPrevented || event.ctrlKey || event.altKey || event.metaKey) return;
    const available = tabs.filter((tab) => !tab.disabled);
    const index = available.findIndex((tab) => tab.value === event.currentTarget.dataset.tabValue);
    const next = event.key === 'Home' ? 0 : event.key === 'End' ? available.length - 1 : event.key === 'ArrowRight' ? (index + 1) % available.length : event.key === 'ArrowLeft' ? (index - 1 + available.length) % available.length : null;
    const tab = next === null ? undefined : available[next];
    if (tab !== undefined) { event.preventDefault(); choose(tab.value); }
  };
  const contents = (tab: TabDefinition<Value>) => <>{tab.icon !== undefined && <span className="flex shrink-0 text-text-subtle">{tab.icon}</span>}<span className="min-w-0 text-left wrap-anywhere">{tab.label}</span>{tab.count !== undefined && <Badge count={tab.count} className="h-5 min-w-5 shrink-0 text-xs" />}</>;
  const panelAttributes = (tab: TabDefinition<Value>) => navigation ? {} : {
    role: 'region' as const, 'aria-labelledby': undefined, 'aria-label': tab.menuLabel ?? (typeof tab.label === 'string' ? tab.label : label),
  };
  const strip=<div data-navigation-strip="tabs" hidden={!navigation} style={navigation ? undefined : { display: 'none' }} className={cx('relative flex min-w-0 max-w-full shrink-0 items-stretch border-b border-border', listClassName)}>
      <Primitive.List ref={list} aria-label={label} className={cx('flex min-w-0 flex-1 items-stretch', oneRow ? 'flex-nowrap overflow-x-auto' : 'flex-wrap')}>
        {tabs.map((tab) => <Primitive.Trigger key={tab.value} value={tab.value} disabled={tab.disabled} data-tab-value={tab.value} aria-label={tab.menuLabel} onKeyDown={onTabKey}
          className={cx(TAB_TRIGGER, oneRow && 'shrink-0 whitespace-nowrap', 'text-text-muted hover:text-text data-[state=active]:text-text after:absolute after:inset-x-2 after:bottom-0 after:h-0.5 after:rounded-full after:bg-transparent data-[state=active]:after:bg-accent disabled:cursor-not-allowed disabled:text-text-disabled')}>
          {contents(tab)}
        </Primitive.Trigger>)}
      </Primitive.List>
      {observation !== undefined && <DeviceChoiceFacts observation={observation} current={selected?.menuLabel ?? selected?.label} saved={saved?.menuLabel ?? saved?.label} subject={label} className="px-2" />}
    </div>;
  const panels=tabs.map((tab) => <Primitive.Content key={tab.value} value={tab.value} {...panelAttributes(tab)} className={cx('min-w-0', panelClassName)}>{tab.panelBoundary === false ? tab.panel : <ContentBoundary resetKey={tab.value}>{tab.panel}</ContentBoundary>}</Primitive.Content>);
  return <Primitive.Root value={value} onValueChange={(next) => onValueChange(next as Value)} className={cx('flex min-w-0 flex-col', className)}>
    {frame===undefined ? <>{strip}{panels}</> : frame(strip,panels)}
  </Primitive.Root>;
}
