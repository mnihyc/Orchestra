import { mark as perfMark } from '@/lib/marks';
import { shapeOfTab, TabSkeleton } from '@/features/workbench/TabSkeleton';
import { selectContentTab } from '@/features/workbench/contentNavigation';
import { LiveThreadStateIcon } from './ThreadIcon';
/** The workbench drawn from its layout tree: every group of tabs in its area, each view kept alive while its tab moves, and a tab carried from one place to another by pointer or by keyboard.
 *
 * Three things meet here. The frame of areas and borders is the shared `Workbench`. The layout
 * tree says which groups stand in which area and which tab is in front. And every view is drawn
 * once, in a place of its own outside the frame, and shown in whichever group holds its tab: so a
 * view that is moved, or whose group is split, keeps what it was showing and what was typed in it.
 */
import { useNodeLabel } from '@/features/navigation/placeLabels';
import { CachedTabNames, useTabCaptions } from './TabNames';
import { DocumentMarksProvider, forgetDocumentMarks } from '@/features/documents/marks';
import { explicitPanelTarget, moveScoped, panelReadForTarget, panelContinuation } from '@/features/workbench/panelScope';
import { openFinder } from '@/features/finder/store';
import { ArrangementMenu } from '@/features/workbench/Arrangements';
import { Button } from '@/ui/Button';
import { ViewInstanceProvider } from '@/features/workbench/instance';
import { ViewWindowLease } from '@/features/workbench/ViewWindow';
import { FocusedContentMetadata } from '@/features/workbench/PageView';
import { contentAddress, contentLocation, contentTarget } from './contentAddress';
import { usePageContent } from './pageContent';
import { pageCanReadBeforeShell } from './pageReads';
import { WorkspaceContext } from './WorkspaceContext';
import { ThreadReadProvider } from '@/realtime/threadReadContext';
import { contentThreadRead } from '@/realtime/threadScope';
import { useRetainedThread } from '@/realtime/live';
import { InspectorContext } from '@/shell/RouteContext';
import { forgetScreenHeading, useCurrentHeading } from '@/shell/screen';
import { useTabName, isContentTab } from '@/features/workbench/store';
import { ViewCompactContext, ViewShapeContext, type Shape } from '@/features/workbench/Narrow';
import {
  DndContext,
  DragOverlay,
  KeyboardSensor,
  PointerSensor,
  useDndContext,
  useDraggable,
  useDroppable,
  useSensor,
  useSensors,
} from '@dnd-kit/core';
import { PanelBottomClose, PanelLeftClose, PanelRightClose, Pin, SquareDashedMousePointer } from 'lucide-react';
import { type ReactNode, Fragment, memo, Suspense, useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { pageHtmlReads } from '@/api/htmlReads';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';

import { frameLimits } from '@/features/workbench/Arrangements';
import { useThreadWindowLifetime } from '@/features/workbench/threadWindows';
import {
  allGroups,
  type AreaId,
  type BarId,
  barHasViews,
  findTab,
  type Group,
  type Layout,
  type InspectorTarget,
  type MainNode,
  mainGroups,
  removeEmptyMainGroup,
  resizeBar,
  resizeSplit,
  setBarOpen,
  selectContainer,
  type Side,
  type Tab,
  type Target,
  toggleMaximized,
} from '@/features/workbench/layout';
import {
  areaName,
  carryBetweenSpots,
  DRAG_STARTS_AFTER_PX,
  type DropSpot,
  groupName,
  overSpot,
  spotId,
  spotLabel,
  viewDragAnnouncements,
} from '@/features/workbench/MoveView';
import { RightBarOverMain, useShape } from '@/features/workbench/Narrow';
import { sectionElementId, SideBarView } from '@/features/workbench/Sections';
import { viewChoice } from '@/features/workbench/choiceWords';
import { useWorkbenchChoiceHelp } from '@/features/workbench/choiceHelp';
import { forgetViewOpening, openingForView, showViewOpening, ViewOpening } from '@/features/workbench/viewOpening';
import { forgetViewActions, ViewActionSlot } from '@/features/workbench/actions';
import { viewKey } from '@/features/workbench/viewIdentity';
import { useWorkbench } from '@/features/workbench/store';
import { useFrameReadiness } from '@/shell/FrameReadiness';
import { tabEntries } from '@/features/workbench/Tabs';
import { useShallow } from 'zustand/react/shallow';
import { SlideOutBar } from './SlideOutBar';
import { usePeek } from './peek';
import { useInterfaceReading } from '@/lib/interfaceReading';
import { retainedClosedTabs } from '@/features/workbench/persistence';
import { prunePresentations } from '@/features/workbench/presentation';
import { useSidebarPreferences } from '@/features/navigation/preferences';
import { useViews, type ViewDefinition, type ViewProps, viewOf } from '@/features/workbench/views';
import { useWorkbenchBars } from '@/features/workbench/availability';
import { AddViewButton } from '@/features/workbench/OpenViews';
import { cx } from '@/ui/cx';
import { EmptyState } from '@/ui/EmptyState';
import { ContentBoundary } from '@/ui/ContentBoundary';
import { IconButton } from '@/ui/IconButton';
import { SkeletonRows } from '@/ui/Skeleton';
import { ViewGroup } from '@/ui/ViewGroup';
import { ViewTab } from '@/ui/ViewTab';
import { type BarSpec, SplitView, Workbench } from '@/ui/Workbench';

const tabElementId = (tabId: string) => `tab-${tabId}`;
const panelIdOf = (groupId: string) => `panel-${groupId}`;
const SLIDING_BARS = ['left', 'right'] as const;

// ---------------------------------------------------------------- views that outlive their place

/** The element each view is drawn into. A group shows a view by taking its element in. */
const homes = new Map<string, HTMLElement>();

function homeOf(key: string): HTMLElement {
  let home = homes.get(key);
  if (home === undefined) {
    home = document.createElement('div');
    home.className = 'h-full min-h-0';
    homes.set(key, home);
  }
  return home;
}

function availableGroup(group: Group, hasPorts: boolean): Group {
  return hasPorts || !group.tabs.some((tab) => tab.view === 'ports') ? group : { ...group, tabs: group.tabs.filter((tab) => tab.view !== 'ports') };
}

function frontTab(group: Group): Tab | null {
  return group.tabs.find((tab) => tab.id === group.active) ?? group.tabs[0] ?? null;
}

/** Keeps each saved view's home; its body first mounts when a visible slot leases it. */
export function ViewHost({ layout }: { layout: Layout }) {
  useThreadWindowLifetime();
  const unsaved = useWorkbench((state) => state.unsaved);
  const closed = useWorkbench((state) => state.closedTabs);
  const { kept_closed_tabs: recent, ready: readingReady } = useInterfaceReading();
  const setClosedLimit = useWorkbench((state) => state.setClosedLimit);
  const cachedLimit = useWorkbench((state) => state.closedLimit);
  const retainedCount = readingReady ? recent : cachedLimit;
  useEffect(() => { if (readingReady) setClosedLimit(recent); }, [readingReady, recent, setClosedLimit]);
  const hasPorts = useViews().some((view) => view.name === 'ports');
  const placed = allGroups(layout).flatMap(({ area, group }) => {
    const tabbed = area === 'main' || area === 'bottom';
    const front = tabbed ? frontTab(availableGroup(group, hasPorts)) : null;
    return group.tabs.map((tab) => ({ tab, area, covered: tabbed && tab !== front && viewOf(tab.view)?.window !== true }));
  });
  const retained = [...placed, ...retainedClosedTabs(layout, closed, retainedCount).map(({ tab }) => ({ tab, area: 'main' as const, covered: false }))];
  const keys = retained.map(({ tab }) => viewKey(tab)).join('\n');
  // Removed children finish their presentation cleanup before this parent effect prunes old owners.
  useEffect(() => { prunePresentations(new Set(retained.map(({ tab }) => tab.id))); }, [keys]); // eslint-disable-line react-hooks/exhaustive-deps

  // A view whose tab is gone has no home any more.
  useEffect(() => {
    const live = new Set(keys.split('\n'));
    for (const [key, home] of homes) {
      if (live.has(key)) continue;
      home.remove();
      homes.delete(key);
      forgetViewOpening(key);
      forgetViewActions(key);
      forgetScreenHeading(key);
      forgetDocumentMarks(key);
    }
  }, [keys]);

  const frontPages = placed.filter(({ tab, area, covered }) => area === 'main' && !covered && tab.view === 'page').map(({ tab }) => tab.of?.href ?? '').join('\n');
  return <><AddressedElsewhere frontPages={frontPages} /><CachedTabNames layout={layout} /><FocusedContentMetadata />{placed.filter(({ tab }) => viewOf(tab.view)?.window === true).map(({ tab }) => <ViewWindowLease key={tab.id} tab={tab} />)}{retained.map(({ tab, area, covered }) =>
    <HostedView key={viewKey(tab)} tab={tab} area={area} covered={covered} hold={unsaved.has(tab.id)} />)}</>;
}

/** A document opened at a thread's address holds its background shell read until that thread first paints. Where the content in
 * front of the main area is another page (a kept Chat stands there), the thread is not drawn and nothing would end the hold: it
 * ends two frames after the layout shows another page in front, which also leaves the address's own focusing those frames. */
function AddressedElsewhere({ frontPages }: { frontPages: string }) {
  useEffect(() => {
    const startup = pageHtmlReads();
    // The hold belongs to the document's first address: it is read where the document stands, not through the router.
    const address = window.location.pathname;
    if (startup?.afterThreadContent === undefined || !address.startsWith('/thread/')) return;
    const path = (href: string) => new URL(href, window.location.origin).pathname.replace(/\/$/, '');
    if (frontPages.split('\n').some((href) => href !== '' && path(href) === address.replace(/\/$/, ''))) return;
    let painted = 0;
    const committed = requestAnimationFrame(() => { painted = requestAnimationFrame(() => startup.contentShown?.()); });
    return () => { cancelAnimationFrame(committed); cancelAnimationFrame(painted); };
  }, [frontPages]);
  return null;
}

const HostedView = memo(function HostedView({ tab, area, covered, hold }: ViewProps & { covered: boolean; hold: boolean }) {
  const key = viewKey(tab);
  return createPortal(<ContentBoundary resetKey={key} className="h-full">
    <ViewOpening view={key} route={openingForView(tab.id)} hold={hold} covered={covered}><ViewBody tab={tab} area={area} /></ViewOpening>
  </ContentBoundary>, homeOf(key), key);
});

/** Shows a view in the group that holds its tab, by taking in the element the view is drawn into. */
export function ViewSlot({ tab, primary = false }: { tab: Tab; primary?: boolean }) {
  const frame = useFrameReadiness();
  const ready = frame.ready || frame.pageReady === true && pageCanReadBeforeShell(tab);
  const pending = frame.pending;
  const slot = useRef<HTMLDivElement>(null);
  const key = viewKey(tab);
  useLayoutEffect(() => {
    const parent = slot.current;
    if (parent === null) return;
    const home = homeOf(key);
    parent.appendChild(home);
    // Portal events follow React ownership, while this movable home follows DOM placement.
    // Listen at its actual slot so pointer/keyboard focus updates the addressed pane.
    const focus = () => useWorkbench.getState().focus(tab.id);
    parent.addEventListener('focusin', focus, true);
    parent.addEventListener('pointerdown', focus, true);
    const closeOpening = ready ? showViewOpening(key, openingForView(tab.id)) : () => undefined;
    perfMark('switch/shown', { tab: tab.id });
    const painted = requestAnimationFrame(() => perfMark('switch/painted', { tab: tab.id }));
    return () => {
      cancelAnimationFrame(painted);
      closeOpening();
      parent.removeEventListener('focusin', focus, true);
      parent.removeEventListener('pointerdown', focus, true);
      // Another group may have taken the view in already; then it is no longer this one's to let go.
      if (home.parentElement === parent) parent.removeChild(home);
    };
  }, [key, ready, tab.id]);
  return <div className="h-full min-h-0">
    {!ready && (primary && pending !== null ? pending : <TabSkeleton shape={shapeOfTab(tab)} />)}
    <div ref={slot} hidden={!ready} className="h-full min-h-0" />
  </div>;
}

const RegisteredViewBody = memo(function RegisteredViewBody({ body: Body, tab, area }: ViewProps & Pick<ViewDefinition, 'body'>) {
  return <Body tab={tab} area={area} />;
});

function ViewBody({ tab, area }: { tab: Tab; area: AreaId }) {
  const { t } = useTranslation();
  const definition = useViews().find((candidate) => candidate.name === tab.view);
  const content = isContentTab(tab);
  const focusedContent = useWorkbench((state) => content && state.activeContent === tab.id);
  const explicit = useMemo(() => content ? contentTarget(tab) : explicitPanelTarget(tab), [content, tab]);
  const activeContent = useWorkbench((state) => content || explicit !== null ? null : state.activeContent);
  const page = useWorkbench((state) => activeContent === null ? null : findTab(state.layout, activeContent)?.tab ?? null);
  const source = useMemo(() => page === null ? null : contentTarget(page), [page]);
  const root = useRef<HTMLDivElement>(null);
  usePageContent(focusedContent ? contentAddress(tab) : null, tab.id, root);
  const [shape, setShape] = useState<Shape>('wide');
  const [compact, setCompact] = useState(false);
  const measured = useRef<HTMLElement | null>(null);
  const activeHeading = useCurrentHeading(!content && explicit === null && source === null);
  const orgId = activeHeading?.target?.kind === 'org' ? activeHeading.target.id : null;
  const location = useMemo(() => contentLocation(tab), [tab]);
  const target = useMemo<InspectorTarget | null>(() => explicit ?? source ?? (orgId === null ? null : { kind: 'org', id: orgId }), [explicit, source, orgId]);
  const fixed = !content && (tab.scope?.mode === 'fixed' || tab.of?.thread !== undefined || tab.of?.environment !== undefined);
  const headingOwner = content || fixed ? tab.id : activeContent;
  const instance = useMemo(() => ({ id: tab.id, root, target, headingOwner,
    content, focusedContent }), [tab.id, target, content, headingOwner, focusedContent]);
  const read = useMemo(() => content ? null : panelReadForTarget(tab, target, activeContent, source), [content, tab, target, activeContent, source]);
  const modelRead = useMemo(() => content && target?.kind === 'thread' ? contentThreadRead(target.id, tab.id) : read, [content, target, tab.id, read]);
  useRetainedThread(modelRead);
  useLayoutEffect(() => {
    const element = root.current;
    if (element === null || typeof ResizeObserver === 'undefined') return;
    function breakpoints() {
      const tokens = getComputedStyle(document.documentElement);
      const width = (name: string, fallback: number) => {
        const value = tokens.getPropertyValue(name).trim(), size = Number.parseFloat(value);
        return !Number.isFinite(size) ? fallback : value.endsWith('rem') ? size * (Number.parseFloat(tokens.fontSize) || 16) : size;
      };
      return { medium: width('--screen-md', 900), large: width('--screen-lg', 1200), compactAt: width('--breakpoint-sm', 640) };
    }
    let limits: ReturnType<typeof breakpoints> | undefined;
    const measure = (size: number) => {
      if (size <= 0) return;
      const { medium, large, compactAt } = limits ??= breakpoints();
      measured.current = element;
      setShape(size >= large ? 'wide' : size >= medium ? 'medium' : 'small');
      setCompact(size < compactAt);
    };
    // The first mount needs its shape immediately. A kept node already has it, and observing
    // again delivers the actual size before paint even if its new slot is a different width.
    const observer = new ResizeObserver(([entry]) => { if (entry !== undefined) measure(entry.contentRect.width); });
    observer.observe(element);
    if (measured.current !== element) measure(element.clientWidth);
    return () => observer.disconnect();
  }, []);
  const Body = definition?.body;
  const contentBody = <ViewInstanceProvider value={instance}><ViewShapeContext.Provider value={shape}><ViewCompactContext.Provider value={compact}>
    {target?.workspace !== undefined ? <WorkspaceContext source={target.workspace} location={content ? location : null} />
      : fixed && target !== null ? <InspectorContext target={target} continuation={panelContinuation(tab)} /> : null}
    {definition !== undefined && tab.view !== 'changes' && <InstanceName id={tab.id} content={content} fixed={fixed} target={target} location={content ? location : null} title={t(definition.title)} />}
    <Suspense fallback={<SkeletonRows rows={5} />}>
      {Body === undefined ? <EmptyState compact icon={<SquareDashedMousePointer aria-hidden />} title={t('workbench.view.unknown')} /> : <RegisteredViewBody body={Body} tab={tab} area={area} />}
    </Suspense>
  </ViewCompactContext.Provider></ViewShapeContext.Provider></ViewInstanceProvider>;
  const body = target?.kind === 'document' ? <DocumentMarksProvider owner={headingOwner ?? tab.id} documentId={target.id}>{contentBody}</DocumentMarksProvider> : contentBody;
  return <div ref={root} className="h-full min-h-0 min-w-0" data-view-instance={tab.id}>
    <ThreadReadProvider read={read}>{body}</ThreadReadProvider>
  </div>;
}

function InstanceName({ id, content, fixed, title, target, location }: { id: string; content: boolean; fixed: boolean; title: string; target: InspectorTarget | null; location: ReturnType<typeof contentLocation> }) {
  const heading = useCurrentHeading(content || fixed);
  const qualified = useNodeLabel(heading?.target?.kind === 'thread' ? heading.target.id : undefined, heading?.tabTitle ?? heading?.title);
  const hierarchy = heading?.path?.map((part) => part.redacted ? '…' : part.name).join(' / ');
  const path = location !== null && location.view !== 'page' ? [hierarchy, location.path].filter(Boolean).join(' / ') : hierarchy;
  const pending = (content || fixed) && (heading === null || heading.tabPending === true || target !== null && (heading.views === undefined
    || heading.target !== undefined && (heading.target.kind !== target.kind || heading.target.id !== target.id)));
  useTabName(id, content ? qualified : fixed ? `${title} · ${qualified ?? title}` : null, content ? heading?.icon : undefined, path, pending, content ? heading?.thread : undefined);
  return null;
}

// ---------------------------------------------------------------- a tab, and where one can be dropped

interface TabHandleProps {
  tab: Tab;
  groupId: string;
  groupLabel: string;
  index: number;
  area: AreaId;
  active: boolean;
  tabbable: boolean;
  definition: ViewDefinition | undefined;
  presentedTitle?: string;
}

const TabHandle = memo(function TabHandle({ tab, groupId, groupLabel, index, area, active, tabbable, definition, presentedTitle }: TabHandleProps) {
  const { t } = useTranslation();
  const helpFor = useWorkbenchChoiceHelp();
  const layout = useWorkbench((state) => state.layout);
  const change = useWorkbench((state) => state.change);
  const unsaved = useWorkbench((state) => state.unsaved.has(tab.id));
  const named = useWorkbench((state) => state.named.get(tab.id));
  const baseTitle = named?.title ?? (definition === undefined ? tab.view : t(definition.title));
  const title = presentedTitle ?? baseTitle;
  const target: Target = { to: 'group', group: groupId, index };

  const drag = useDraggable({ id: tab.id, data: { title } });
  const drop = useDroppable({
    id: spotId(target),
    data: { target, label: t('workbench.spots.before', { tab: title, group: groupLabel }) } satisfies DropSpot,
  });
  const { active: carriedTab } = useDndContext();

  // A tab is a tab to a screen reader, also while it can be carried: what the carrying adds is said
  // in the instructions the tab is described by.
  const { 'aria-pressed': _pressed, 'aria-roledescription': _role, role: _button, tabIndex: _stop, ...described } = drag.attributes;
  const Icon = named?.icon ?? definition?.icon;

  return (
    <ViewTab
      id={tabElementId(tab.id)}
      panelId={panelIdOf(groupId)}
      title={title}
      icon={named?.thread === undefined ? Icon === undefined ? null : <Icon aria-hidden /> : <LiveThreadStateIcon display={named.thread.display} threadId={named.thread.id} rootId={named.thread.rootId} />}
      about={named?.path ?? (definition === undefined ? undefined : t(definition.about))}
      active={active}
      tabbable={tabbable}
      unsaved={unsaved}
      kept={false}
      pinned={tab.pinned === true}
      closable={tab.pinned !== true}
      dropBefore={drop.isOver && carriedTab !== null && carriedTab.id !== tab.id}
      carried={drag.isDragging}
      menu={() => tabEntries(layout, tab.id, t, change, helpFor)}
      onSelect={() => selectContentTab(tab.id)}
      onClose={() => useWorkbench.getState().close({ kind: 'tab', tab: tab.id })}
      focusFallback={() => {
        const selected = useWorkbench.getState().focusedMainTab;
        return selected === null ? null : document.getElementById(tabElementId(selected));
      }}
      onDoubleClick={area === 'main' ? () => change((current) => toggleMaximized(current, groupId)) : undefined}
      handleRef={(node) => {
        drag.setNodeRef(node);
        drop.setNodeRef(node);
      }}
      handleProps={{ ...described, ...drag.listeners }}
    />
  );
});

/** The rest of a strip after its tabs: dropping here puts a tab last in the group. */
function StripEnd({ group }: { group: Group }) {
  const { t } = useTranslation();
  const layout = useWorkbench((state) => state.layout);
  const target: Target = { to: 'group', group: group.id };
  const { setNodeRef, isOver } = useDroppable({
    id: spotId(target),
    data: { target, label: spotLabel(layout, target, t) } satisfies DropSpot,
  });
  const { active } = useDndContext();
  return (
    <div ref={setNodeRef} role="presentation" className="relative min-w-4 flex-1">
      {isOver && active !== null && (
        <span aria-hidden className="absolute inset-y-1 left-0 w-0.5 rounded-full bg-accent" />
      )}
    </div>
  );
}

const EDGES: Record<Side, { zone: string; mark: string }> = {
  left: { zone: 'inset-y-0 left-0 w-1/4', mark: 'inset-y-0 left-0 w-1/2' },
  right: { zone: 'inset-y-0 right-0 w-1/4', mark: 'inset-y-0 right-0 w-1/2' },
  up: { zone: 'inset-x-0 top-0 h-1/4', mark: 'inset-x-0 top-0 h-1/2' },
  down: { zone: 'inset-x-0 bottom-0 h-1/4', mark: 'inset-x-0 bottom-0 h-1/2' },
};

function DropZone({ target, zone, mark }: { target: Target; zone: string; mark: string }) {
  const { t } = useTranslation();
  const layout = useWorkbench((state) => state.layout);
  const label = spotLabel(layout, target, t);
  const { setNodeRef, isOver } = useDroppable({ id: spotId(target), data: { target, label } satisfies DropSpot });
  return (
    <>
      <div ref={setNodeRef} className={cx('absolute', zone)} />
      {isOver && (
        <div aria-hidden className={cx('pointer-events-none absolute flex items-center justify-center border-2 border-accent bg-accent/15', mark)}>
          <span className="rounded-sm bg-accent-solid px-2 py-1 text-xs font-medium text-text-on-accent">{label}</span>
        </div>
      )}
    </>
  );
}

/** The places over a group's view where a carried tab can be dropped: on it to join it, on an edge to stand beside it. */
function DropZones({ group, area }: { group: Group; area: AreaId }) {
  const { active } = useDndContext();
  const layout = useWorkbench((state) => state.layout);
  if (active === null) return null;
  const sides = area === 'main' ? (Object.keys(EDGES) as Side[]) : [];
  // The only tab of a group has nowhere to go beside its own group.
  const lone = group.tabs.length === 1 && group.tabs[0]?.id === active.id;
  return (
    <div className="absolute inset-0 z-(--layer-sticky)">
      <DropZone target={{ to: 'group', group: group.id, index: group.tabs.length }} zone="inset-0" mark="inset-0" />
      {!lone &&
        mainGroups(layout.main).length > 0 &&
        sides.map((side) => (
          <DropZone key={side} target={{ to: 'split', group: group.id, side }} zone={EDGES[side].zone} mark={EDGES[side].mark} />
        ))}
    </div>
  );
}

/** A bar that is closed, shown at its edge of the frame while a tab is carried, so that the tab can be put there. */
function Dock({ bar }: { bar: BarId }) {
  const { t } = useTranslation();
  const target: Target = { to: 'area', area: bar };
  const label = areaName(bar, t);
  const { setNodeRef, isOver } = useDroppable({ id: spotId(target), data: { target, label } satisfies DropSpot });
  const place = { left: 'inset-y-2 left-2 w-12', right: 'inset-y-2 right-2 w-12', bottom: 'inset-x-2 bottom-2 h-12' }[bar];
  return (
    <div
      ref={setNodeRef}
      className={cx(
        'absolute z-(--layer-dropdown) flex items-center justify-center rounded-lg border-2 border-dashed text-xs font-medium',
        isOver ? 'border-accent bg-accent-subtle text-accent-text' : 'border-border-strong bg-surface-raised text-text-muted',
        place,
      )}
    >
      <span className={cx(bar !== 'bottom' && '[writing-mode:vertical-rl]')}>{label}</span>
    </div>
  );
}

// ---------------------------------------------------------------- a group in its area

function GroupView({ group: originalGroup, area, actions }: { group: Group; area: AreaId; actions?: ReactNode }) {
  const { ready, pending } = useFrameReadiness();
  const { t } = useTranslation();
  const helpFor = useWorkbenchChoiceHelp();
  const registered = useViews();
  const hasPorts = registered.some((view) => view.name === 'ports');
  const group = availableGroup(originalGroup, hasPorts);
  const layout = useWorkbench((state) => state.layout);
  const focused = useWorkbench((state) => state.focusedGroup === group.id);
  const setFocusedGroup = useWorkbench((state) => state.setFocusedGroup);
  const named = useWorkbench((state) => state.named);
  const unsaved = useWorkbench((state) => state.unsaved);
  const change = useWorkbench((state) => state.change);
  const focusMode = useWorkbench((state) => state.focusMode);
  const screen = useWorkbench((state) => state.screen), arrangement = useWorkbench((state) => state.arrangement);
  const { choose, reset, setFocusMode } = useWorkbench.getState();
  const front = frontTab(group);
  const byId = new Map(group.tabs.map((tab, index) => [tab.id, { tab, index }]));
  const captionTabs = useWorkbench(useShallow((state) => area === 'main' ? mainGroups(state.layout.main).flatMap((item) => item.tabs)
    .filter((tab) => tab.view !== 'ports' || hasPorts) : group.tabs));
  const captions = useTabCaptions(captionTabs);
  const groupLabel = groupName(layout, group.id, t);

  const tabInfo = useMemo(() => group.tabs.map((tab) => {
    const definition = registered.find((view) => view.name === tab.view);
    const Icon = named.get(tab.id)?.icon ?? definition?.icon;
    const label = named.get(tab.id);
    const thread = label?.thread;
    const choice = definition === undefined ? { name: tab.view, description: '' } : viewChoice(definition, t);
    const title = captions.get(tab.id) ?? label?.title ?? choice.name;
    return { id: tab.id, title: t('workbench.choices.tab.name', { name: title }), path: label?.path,
      get unnamedTarget() {
        if (tab.view !== 'page' || label?.source === 'view' || label?.path !== undefined) return null;
        const target = contentTarget(tab);
        return target !== null && (label === undefined || label.title === t(`everything.kinds.${target.kind}`)) ? target : null;
      }, description: t('workbench.choices.tab.description', { description: choice.description }), help: helpFor(title),
      icon: thread === undefined ? Icon === undefined ? undefined : <Icon aria-hidden /> : <LiveThreadStateIcon display={thread.display} threadId={thread.id} rootId={thread.rootId} />, unsaved: unsaved.has(tab.id), closable: tab.pinned !== true,
      onSelect: () => selectContentTab(tab.id), onClose: () => useWorkbench.getState().close({ kind: 'tab', tab: tab.id }) };
  }), [group.tabs, captions, named, unsaved, helpFor, t, registered]);

  return (
    <ViewGroup
      label={groupLabel}
      tabIds={group.tabs.map((tab) => tab.id)}
      activeId={front?.id ?? null}
      tabInfo={tabInfo}
      tabElementId={tabElementId}
      panelId={panelIdOf(group.id)}
      compactTabs={area === 'main' && mainGroups(layout.main).length > 1}
      focused={focused && area === 'main' && mainGroups(layout.main).length > 1}
      onFocusWithin={() => setFocusedGroup(group.id)}
      actions={<>{ready && front !== null && <ViewActionSlot tab={front} />}{focusMode && area === 'main' && focused && <AddViewButton />}{actions}</>}
      stripEnd={<StripEnd group={group} />}
      overlay={<DropZones group={group} area={area} />}
      empty={
        !ready && pending !== null ? pending : <EmptyState
          className="h-full"
          icon={<SquareDashedMousePointer aria-hidden />}
          title={t('workbench.group.empty')}
          action={area === 'main' ? <>
            <Button size="sm" onClick={() => { setFocusedGroup(group.id); openFinder(''); }}>{t('workbench.workspace.open')}</Button>
            {group.retainEmpty === true && <Button size="sm" onClick={() => change((layout) => removeEmptyMainGroup(layout, group.id))}>{t('workbench.workspace.removeGroup')}</Button>}
            <ArrangementMenu screen={screen} current={arrangement} onChoose={choose} onReset={reset} />
            {focusMode && <Button size="sm" onClick={() => setFocusMode(false)}>{t('workbench.workspace.exitFocus')}</Button>}
          </> : undefined}
        />
      }
      renderTab={(tabId, state) => {
        const entry = byId.get(tabId);
        if (entry === undefined) return null;
        return (
          <TabHandle
            key={tabId}
            tab={entry.tab}
            index={entry.index}
            groupId={group.id}
            groupLabel={groupLabel}
            area={area}
            active={state.active}
            tabbable={state.tabbable}
            definition={viewOf(entry.tab.view)}
            presentedTitle={captions.get(tabId)}
          />
        );
      }}
    >
      {front !== null && <ViewSlot tab={front} primary={area === 'main' && mainGroups(layout.main)[0]?.id === group.id} />}
    </ViewGroup>
  );
}


function MainTree({ node }: { node: MainNode }) {
  const { t } = useTranslation();
  const change = useWorkbench((state) => state.change);
  if (node.kind === 'group') return <GroupView group={node} area="main" />;
  // A split whose parts change is drawn anew with the shares the layout holds for them.
  const shape = node.children.map((child) => child.id).join('|');
  return (
    <SplitView
      key={shape}
      id={node.id}
      direction={node.direction}
      sashLabel={t('workbench.sash.groups')}
      onShares={(shares) => change((current) => resizeSplit(current, node.id, shares))}
      parts={node.children.map((child, index) => ({
        id: child.id,
        share: node.sizes[index] ?? 100 / node.children.length,
        content: <MainTree node={child} />,
      }))}
    />
  );
}

// ---------------------------------------------------------------- the board

function MainPanes() {
  const main = useWorkbench((state) => state.layout.main);
  const maximized = useWorkbench((state) => state.layout.maximized);
  const group = maximized === null ? undefined : mainGroups(main).find((candidate) => candidate.id === maximized);
  return group === undefined ? <MainTree node={main} /> : <GroupView group={group} area="main" />;
}

export interface BoardProps {
  rail: ReactNode;
  /** What spans the main area and the right bar, above their tabs. */
  top: ReactNode;
  status: ReactNode;
  /** A native authority transition pauses content while the frame stays reachable. */
  pending?: ReactNode;
}

const CLOSE_ICONS = { left: PanelLeftClose, right: PanelRightClose, bottom: PanelBottomClose };

export function Board({ rail, top, status, pending }: BoardProps) {
  const { t } = useTranslation();
  const layout = useWorkbenchBars();
  const change = useWorkbench((state) => state.change);
  const overlay = useWorkbench((state) => state.overlay);
  const setOverlay = useWorkbench((state) => state.setOverlay);
  const shape = useShape();
  const [limits] = useState(frameLimits);
  const [carried, setCarried] = useState<{ id: string; title: string } | null>(null);
  const carriedMoved = useRef(false);
  const dragAnnouncements = viewDragAnnouncements(() => useWorkbench.getState().layout, t);

  const sensors = useSensors(
    useSensor(PointerSensor, { activationConstraint: { distance: DRAG_STARTS_AFTER_PX } }),
    useSensor(KeyboardSensor, {
      coordinateGetter: carryBetweenSpots,
      // Space picks a tab up; Enter brings it to the front and is left alone.
      keyboardCodes: { start: ['Space'], cancel: ['Escape'], end: ['Enter', 'Space'] },
    }),
  );

  const bar = (id: BarId): BarSpec => {
    const Close = CLOSE_ICONS[id];
    const floating = id !== 'bottom' && overlay === id && !layout[id].open;
    const close = () => { if (floating) setOverlay(null); else change((current) => setBarOpen(current, id, false)); };
    return {
      open: pending === undefined && layout[id].open,
      size: layout[id].size,
      min: limits[id].min,
      max: limits[id].max,
      usable: barHasViews(layout, id),
      sashLabel: t(`workbench.sash.${id}`),
      onOpenChange: (open) => change((current) => setBarOpen(current, id, open)),
      onResize: (size) => change((current) => resizeBar(current, id, size)),
      content: id !== 'bottom' ? <SideBarView bar={id} layout={layout[id]} renderView={(tab) => <ViewSlot tab={tab} />}
        onSelectContainer={(name) => change((current) => { const next = selectContainer(current, id, name); return floating ? { ...next, [id]: { ...next[id], open: false } } : next; })}
        addView={null}
        actions={<>{floating && <IconButton size="sm" label={t('workbench.bars.pin')} icon={<Pin aria-hidden />} onClick={() => {
          change((current) => setBarOpen(current, id, true)); setOverlay(null);
          requestAnimationFrame(() => document.querySelector<HTMLElement>(`[data-workbench-bar="${id}"] button`)?.focus());
        }} />}
          <IconButton size="sm" label={t(`workbench.bars.close.${id}`)} icon={<Close aria-hidden />} onClick={close} /></>} /> : (
        <GroupView
          group={layout.bottom.group}
          area="bottom"
          actions={
            <>
              <IconButton size="sm" label={t(`workbench.bars.close.${id}`)} icon={<Close aria-hidden />} onClick={close} />
            </>
          }
        />
      ),
    };
  };

  const spotOf = (data: unknown): DropSpot | null => (data as DropSpot | undefined) ?? null;
  const focusMode = useWorkbench((state) => state.focusMode);
  const beside = shape === 'wide' || focusMode;
  // A hidden bar peeks only for a person who chose that, and only after the pointer has rested at its edge.
  // The choice is read once the frame's one bootstrap has answered; until then the cache or this device's last copy stands, and no request of its own is made.
  const { peek } = useSidebarPreferences();
  usePeek({
    enabled: peek === true && !focusMode && pending === undefined,
    bars: SLIDING_BARS.filter((id) => (id !== 'right' || beside) && barHasViews(layout, id) && !layout[id].open),
    onPeek: setOverlay,
  });

  return (
    <DndContext
      sensors={sensors}
      collisionDetection={overSpot}
      accessibility={{
        screenReaderInstructions: { draggable: t('workbench.drag.instructions') },
        announcements: {
          ...dragAnnouncements,
          // A view let go where it was picked up was carried nowhere: nothing is said of a spot, and it is put back.
          onDragOver: (event) => (carriedMoved.current ? dragAnnouncements.onDragOver(event) : undefined),
          onDragEnd: (event) => (carriedMoved.current ? dragAnnouncements.onDragEnd(event) : t('workbench.drag.putBack')),
        },
      }}
      onDragStart={({ active }) => {
        carriedMoved.current = false;
        setCarried({ id: String(active.id), title: (active.data.current as { title: string }).title });
      }}
      onDragMove={({ delta }) => { if (delta.x !== 0 || delta.y !== 0) carriedMoved.current = true; }}
      onDragCancel={() => setCarried(null)}
      onDragEnd={({ active, over }) => {
        setCarried(null);
        // Picking up and dropping without carrying must not append a section to its own container.
        if (!carriedMoved.current) return;
        const spot = spotOf(over?.data.current);
        if (spot === null) return;
        const tabId = String(active.id);
        change((current) => moveScoped(current, tabId, spot.target), tabId);
        // After popup drop targets close and the new slot mounts, the keyboard goes with the view.
        requestAnimationFrame(() => requestAnimationFrame(() => document.getElementById(findTab(useWorkbench.getState().layout, tabId)?.section === undefined ? tabElementId(tabId) : sectionElementId(tabId))?.focus()));
      }}
    >
      <Workbench focusMode={focusMode}
        // The frame is laid out anew when the right bar gains or loses its place beside the main area.
        key={beside ? 'beside' : 'over'}
        rail={rail}
        top={top}
        status={status}
        left={bar('left')}
        right={!focusMode && beside ? bar('right') : null}
        bottom={bar('bottom')}
        main={
          <main id="main-content" data-main-area data-area-stop tabIndex={-1} aria-label={t('workbench.areas.main')} className="relative h-full outline-none">
            {pending !== undefined ? pending : <MainPanes />}
            {carried !== null && !layout.left.open && <Dock bar="left" />}
            {carried !== null && (!layout.right.open || !beside) && <Dock bar="right" />}
            {carried !== null && !layout.bottom.open && <Dock bar="bottom" />}
          </main>
        }
      />
      {!focusMode && pending === undefined && SLIDING_BARS.map((id) => {
        if (id === 'right' && !beside) return null;
        const usable = barHasViews(layout, id);
        return <Fragment key={id}>
          <SlideOutBar bar={id} size={layout[id].size} open={usable && overlay === id && !layout[id].open} docked={layout[id].open} onClose={() => setOverlay(null)}>{bar(id).content}</SlideOutBar>
        </Fragment>;
      })}
      {!beside && (
        <RightBarOverMain open={pending === undefined && overlay === 'right'} onOpenChange={(open) => setOverlay(open ? 'right' : null)}>
          <SideBarView bar="right" layout={layout.right} renderView={(tab) => <ViewSlot tab={tab} />}
            externalSwitcher
            addView={null}
            actions={<IconButton size="sm" label={t('workbench.bars.close.right')} icon={<PanelRightClose aria-hidden />} onClick={() => setOverlay(null)} />} />
        </RightBarOverMain>
      )}
      <DragOverlay dropAnimation={null}>
        {carried !== null && (
          <div className="inline-flex h-(--control-sm) cursor-grabbing items-center gap-2 rounded-md border border-border-strong bg-surface-raised px-2 text-sm text-text shadow-md">
            {carried.title}
          </div>
        )}
      </DragOverlay>
    </DndContext>
  );
}
