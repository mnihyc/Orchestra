/** One document-level fallback for text shortened by CSS or an explicitly recorded preview.
 * Pointer/focus events are delegated; mutations and resizes only maintain keyboard reach, never a
 * listener per row. Explicit Tooltip triggers keep their own content and behavior.
 */
import { FLOATING_EDGE as EDGE, FLOATING_GAP as GAP, floatingClasses, floatingRoom } from '@/ui/floating';
import { onPromptOpened } from '@/ui/PromptScope';
import { AUTOMATIC_FOCUS } from '@/ui/focus';
import { inspectionOpen, surfaceOpen } from '@/ui/surfaces';

export const OVERFLOW_REST_MS = 400;
/** Enough time to cross the same six-pixel gap used by the ordinary tooltip. */
const LEAVE_MS = 100;
const CONTROLS = 'a[href],button,input,select,textarea,summary,[contenteditable="true"],[role="button"],[role="link"],[role="tab"],[role="treeitem"],[role="menuitem"],[role="option"],[role="combobox"],[role="checkbox"],[role="radio"],[role="switch"]';
const EXCLUDED = 'script,style,[hidden],[inert],[aria-hidden="true"],[role="tooltip"],[data-tooltip-content]';

/** The value stays text, never HTML. Manual previews retain their original in one explicit member. */
function renderedText(element: { innerText?: string; textContent: string | null }): string {
  if (element instanceof HTMLInputElement && element.type === 'text' && element.getAttribute('role') === 'combobox') return element.value;
  // DOM implementations without layout (including the unit harness) have no innerText.
  return element.innerText ?? element.textContent ?? '';
}
export function overflowText(element: HTMLElement): string {
  const shown = renderedText(element).trim();
  const title = element.getAttribute('title');
  return (element.getAttribute('data-overflow-text') ?? (shown.includes('…') && title !== null && title.length > shown.length ? title : shown)).trim();
}

const ELLIPSIS_WORD = /(?:^|\s)ellipsis(?:\s|$)/;

function clipsText(style: CSSStyleDeclaration): boolean {
  return ELLIPSIS_WORD.test(style.textOverflow) ||
    Number.parseInt(style.getPropertyValue('-webkit-line-clamp') || style.getPropertyValue('line-clamp'), 10) > 0;
}

/** The properties that let CSS shorten text. None of them is inherited, so only an element that a
 * rule or its own style gives one of them can shorten anything. */
const CLIPPING_PROPERTIES = ['text-overflow', '-webkit-line-clamp', 'line-clamp'] as const;

function declaresClipping(style: CSSStyleDeclaration | undefined): boolean {
  return style !== undefined && CLIPPING_PROPERTIES.some((name) => style.getPropertyValue(name) !== '');
}

/** The CSSOM members a rule of any kind may have. */
type AnyRule = CSSRule & { selectorText?: string; style?: CSSStyleDeclaration; cssRules?: CSSRuleList; styleSheet?: CSSStyleSheet | null };

/** Whether a declaration anywhere in `rules` may shorten text. */
function anyClipping(rules: CSSRuleList): boolean {
  return (Array.from(rules) as AnyRule[]).some((rule) => declaresClipping(rule.style) || (rule.cssRules !== undefined && anyClipping(rule.cssRules)));
}

/** Adds to `found` the selectors of the rules that may shorten text. False when some rule's elements
 * cannot be named by one selector (an unreadable import, a nested or keyframe declaration). */
function clippingRules(rules: CSSRuleList, found: string[]): boolean {
  for (const rule of Array.from(rules) as AnyRule[]) {
    if (rule.styleSheet !== undefined) {
      if (rule.styleSheet === null) continue;
      let imported: CSSRuleList;
      try { imported = rule.styleSheet.cssRules; } catch { return false; }
      if (!clippingRules(imported, found)) return false;
    } else if (typeof rule.selectorText === 'string') {
      if (declaresClipping(rule.style)) found.push(rule.selectorText);
      // A nested rule's selector is relative to this one's.
      if (rule.cssRules !== undefined && anyClipping(rule.cssRules)) return false;
    } else if (declaresClipping(rule.style) || (rule.cssRules !== undefined && !clippingRules(rule.cssRules, found))) return false;
  }
  return true;
}

const sheetSelectors = new WeakMap<CSSStyleSheet, { count: number; selectors: readonly string[] | null }>();

/** One selector for every loaded rule that may shorten text ('' when none does), or null when the
 * loaded sheets cannot say, and every element with text is then asked for its style. */
function clippingSelector(doc: Document): string | null {
  const owner: { adoptedStyleSheets?: readonly CSSStyleSheet[] } = doc;
  const selectors: string[] = [];
  for (const sheet of [...Array.from(doc.styleSheets), ...(owner.adoptedStyleSheets ?? [])]) {
    let rules: CSSRuleList;
    try { rules = sheet.cssRules; } catch { return null; }
    let known = sheetSelectors.get(sheet);
    if (known?.count !== rules.length) {
      const found: string[] = [];
      // A selector relative to a scope or a parent rule names no element by itself.
      const named = clippingRules(rules, found) && found.every((selector) => {
        if (/(?:^|[^\\])(?:&|:scope\b)/.test(selector)) return false;
        try { doc.documentElement.matches(selector); return true; } catch { return false; }
      });
      known = { count: rules.length, selectors: named ? found : null };
      sheetSelectors.set(sheet, known);
    }
    if (known.selectors === null) return null;
    selectors.push(...known.selectors);
  }
  return selectors.join(',');
}

function keyboardOwner(element: HTMLElement): HTMLElement | null {
  if (element.matches(CONTROLS) || element.hasAttribute('tabindex')) return element;
  return element.parentElement?.closest<HTMLElement>(CONTROLS) ?? null;
}

/** Both a clipping rule and actual lost space are needed: a truncate class alone loses nothing. */
export function textOverflows(element: HTMLElement): boolean {
  if (element.closest(EXCLUDED) !== null || (element.clientWidth === 0 && element.clientHeight === 0)) return false;
  const style = getComputedStyle(element);
  if (style.display === 'none' || style.visibility === 'hidden') return false;
  const cssLoss = clipsText(style) && (element.scrollWidth > element.clientWidth || element.scrollHeight > element.clientHeight);
  if (!cssLoss && !element.hasAttribute('data-overflow-text') && !element.hasAttribute('title')) return false;
  const shown = renderedText(element).trim();
  const title = element.getAttribute('title');
  const recorded = element.getAttribute('data-overflow-text') ?? (shown.includes('…') && title !== null && title.length > shown.length ? title : null);
  return (cssLoss || (recorded !== null && recorded.trim() !== shown)) && overflowText(element) !== '';
}

/** An unrelated field hint is not an existing tooltip. The fallback's own description is ignored. */
export function hasOwnTooltip(element: HTMLElement, focusTarget?: HTMLElement): boolean {
  const trigger = element.closest('[data-tooltip-trigger]');
  if (trigger !== null && (focusTarget === undefined || trigger.contains(focusTarget))) return true;
  for (let current: HTMLElement | null = element; current !== null; current = current.parentElement) {
    if (focusTarget !== undefined && !current.contains(focusTarget)) continue;
    const ids = current.getAttribute('aria-describedby')?.split(/\s+/) ?? [];
    if (ids.some((id) => {
      const description = element.ownerDocument.getElementById(id);
      return description?.getAttribute('role') === 'tooltip' && !description.hasAttribute('data-overflow-tooltip');
    })) return true;
  }
  return false;
}

interface Installation { users: number; dispose: () => void }
const installed = new WeakMap<Document, Installation>();
let serial = 0;

/** A provider may be nested in a dialog or test harness; its document still has just one handler. */
export function installOverflowTooltips(doc: Document): () => void {
  const existing = installed.get(doc);
  if (existing !== undefined) {
    existing.users += 1;
    return () => release(doc, existing);
  }
  const context = doc.defaultView;
  if (context === null) return () => undefined;
  const view: Window = context;
  const candidates = new Set<HTMLElement>();
  const tabStops = new Set<HTMLElement>();
  const dirty = new Set<HTMLElement>();
  const removed = new Set<Element>();
  let frame: number | null = null;
  let later: number | undefined;
  let opening: number | undefined;
  let leaving: number | undefined;
  let pointer: HTMLElement | null = null;
  let focus: HTMLElement | null = null;
  let dismissed: HTMLElement | null = null;
  let active: { source: HTMLElement; owner: HTMLElement; tooltip: HTMLDivElement; keyboard: boolean } | null = null;

  function hide() {
    view.clearTimeout(opening);
    view.clearTimeout(leaving);
    opening = undefined;
    leaving = undefined;
    if (active === null) return;
    const { owner, source, tooltip } = active;
    if (!candidates.has(source)) sizes?.unobserve(source);
    const remaining = (owner.getAttribute('aria-describedby') ?? '').split(/\s+/).filter((id) => id !== '' && id !== tooltip.id);
    if (remaining.length === 0) owner.removeAttribute('aria-describedby');
    else owner.setAttribute('aria-describedby', remaining.join(' '));
    tooltip.remove();
    active = null;
  }

  function completeValue(source: HTMLElement, focusTarget?: HTMLElement): string {
    const values = focusTarget?.contains(source)
      ? [source, ...Array.from(focusTarget.querySelectorAll<HTMLElement>('*'))].filter((element) => textOverflows(element) && !hasOwnTooltip(element, focusTarget)).map(overflowText)
      : [overflowText(source)];
    const unique = [...new Set(values)];
    return unique.filter((value) => !unique.some((other) => other !== value && other.includes(value))).join('\n');
  }
  function show(source: HTMLElement, keyboard: boolean, immediate = false) {
    view.clearTimeout(leaving);
    leaving = undefined;
    const focusTarget = keyboard && doc.activeElement instanceof HTMLElement ? doc.activeElement : undefined;
    const ownerNow = focusTarget?.contains(source) ? focusTarget : keyboardOwner(source) ?? source;
    const whole = completeValue(source, focusTarget);
    if (source === dismissed) return;
    if (active?.source === source && textOverflows(source) && active.tooltip.textContent === whole && active.owner === ownerNow) {
      active.keyboard = keyboard;
      return;
    }
    hide();
    if (!textOverflows(source) || hasOwnTooltip(source, focusTarget)) return;
    // Browsers already show a complete native title on hover, but not on keyboard focus.
    const title = source.closest('[title]')?.getAttribute('title');
    if (!keyboard && title?.includes(overflowText(source))) return;
    const open = () => {
      opening = undefined;
      if (!source.isConnected || !textOverflows(source) || hasOwnTooltip(source, focusTarget)) return;
      const tooltip = doc.createElement('div');
      serial += 1;
      tooltip.id = `orch-overflow-tooltip-${serial}`;
      tooltip.setAttribute('role', 'tooltip');
      tooltip.setAttribute('data-overflow-tooltip', '');
      tooltip.textContent = completeValue(source, focusTarget);
      tooltip.className = `${floatingClasses} z-(--layer-tooltip) overflow-auto rounded-sm bg-text px-2 py-1 text-xs whitespace-pre-wrap wrap-anywhere text-bg shadow-md`;
      Object.assign(tooltip.style, { position: 'fixed', left: `${EDGE}px`, top: `${EDGE}px` });
      // The words of a clickable control (a row of a list) are its own: the hint stands over its neighbours, so it never takes their click.
      if (source.closest(CONTROLS) !== null) tooltip.style.pointerEvents = 'none';
      doc.body.append(tooltip);
      const anchor = source.getBoundingClientRect();
      const size = tooltip.getBoundingClientRect();
      const width = doc.documentElement.clientWidth || view.innerWidth;
      const height = doc.documentElement.clientHeight || view.innerHeight;
      // A keyboard hint can appear between pointer-down and click. Keep it clear of its
      // trigger so a long value cannot swallow the act that opened that control.
      const room = floatingRoom(anchor, height, size.height);
      tooltip.style.setProperty('--floating-height', `${room.height}px`);
      const bounded = tooltip.getBoundingClientRect();
      tooltip.style.left = `${Math.max(EDGE, Math.min(anchor.left, width - bounded.width - EDGE))}px`;
      tooltip.style.top = `${Math.max(EDGE, Math.min(room.above ? anchor.top - bounded.height - GAP : anchor.bottom + GAP, height - bounded.height - EDGE))}px`;
      const owner = focusTarget?.contains(source) ? focusTarget : keyboardOwner(source) ?? source;
      const ids = (owner.getAttribute('aria-describedby') ?? '').split(/\s+/).filter(Boolean);
      owner.setAttribute('aria-describedby', [...ids, tooltip.id].join(' '));
      active = { source, owner, tooltip, keyboard };
      if (!candidates.has(source)) sizes?.observe(source);
    };
    if (keyboard || immediate) open();
    else opening = view.setTimeout(open, OVERFLOW_REST_MS);
  }

  function candidate(eventTarget: EventTarget | null, keyboard: boolean): HTMLElement | null {
    let hit = eventTarget instanceof Element ? eventTarget : null;
    while (hit !== null && !(hit instanceof HTMLElement)) hit = hit.parentElement;
    if (!(hit instanceof HTMLElement) || hit.closest('[role="tooltip"],[data-tooltip-content]') !== null
      || keyboard && hit.closest(`[${AUTOMATIC_FOCUS}]`) !== null) return null;
    const target = hit;
    for (let element: HTMLElement | null = target; element !== null && element !== doc.body; element = element.parentElement) {
      if (textOverflows(element) && !hasOwnTooltip(element, keyboard ? target : undefined)) return element;
    }
    // A link/button receives focus even when it is a child label that actually clips.
    return target.matches(CONTROLS) ? Array.from(target.querySelectorAll<HTMLElement>('*')).find((element) => textOverflows(element) && !hasOwnTooltip(element, keyboard ? target : undefined)) ?? null : null;
  }

  function reconsider() {
    const source = focus ?? pointer;
    if (source === null) hide();
    else show(source, focus !== null);
  }
  function over(event: PointerEvent) {
    if (event.pointerType === 'touch') return;
    if (event.target instanceof Node && active?.tooltip.contains(event.target) === true) {
      view.clearTimeout(leaving);
      return;
    }
    pointer = candidate(event.target, false);
    if (pointer !== null && pointer !== dismissed) dismissed = null;
    if (pointer === null) reconsider();
    else show(pointer, false);
  }
  function out(event: PointerEvent) {
    const next = event.relatedTarget;
    if (next instanceof Node && (pointer?.contains(next) === true || active?.tooltip.contains(next) === true)) return;
    if (dismissed === pointer && dismissed !== focus) dismissed = null;
    pointer = null;
    view.clearTimeout(opening);
    leaving = view.setTimeout(reconsider, LEAVE_MS);
  }
  function focused(event: FocusEvent) {
    focus = candidate(event.target, true);
    if (focus !== dismissed) dismissed = null;
    reconsider();
  }
  function blurred(event: FocusEvent) {
    focus = candidate(event.relatedTarget, true);
    dismissed = null;
    reconsider();
  }
  function key(event: KeyboardEvent) {
    if (event.key !== 'Escape') return;
    const top = active !== null && !event.isComposing;
    dismissed = active?.source ?? focus ?? pointer;
    hide();
    // This value hint sits above an inspection or prompt. Its Escape must finish
    // before that underlying layer handles the same key.
    // With a list, a menu or a dialog open the key is that surface's: the hint closes and the same key goes on to it. An inspection card
    // is drawn between the hint and those: the hint is the top layer, and the key closes it alone.
    if (top && (!surfaceOpen(doc) || inspectionOpen(doc))) { event.preventDefault(); event.stopPropagation(); }
  }
  function anchorVisible(source: HTMLElement): boolean {
    const box = source.getBoundingClientRect();
    let left = Math.max(0, box.left), right = Math.min(doc.documentElement.clientWidth || view.innerWidth, box.right);
    let top = Math.max(0, box.top), bottom = Math.min(doc.documentElement.clientHeight || view.innerHeight, box.bottom);
    for (let parent = source.parentElement; parent !== null && right > left && bottom > top; parent = parent.parentElement) {
      const style = view.getComputedStyle(parent);
      const clipX = /^(auto|scroll|hidden|clip|overlay)$/.test(style.overflowX);
      const clipY = /^(auto|scroll|hidden|clip|overlay)$/.test(style.overflowY);
      if (!clipX && !clipY) continue;
      const bounds = parent.getBoundingClientRect();
      if (clipX) { left = Math.max(left, bounds.left); right = Math.min(right, bounds.right); }
      if (clipY) { top = Math.max(top, bounds.top); bottom = Math.min(bottom, bounds.bottom); }
    }
    return right > left && bottom > top;
  }
  function layoutChanged() {
    const reading = active, hovered = pointer;
    let source: HTMLElement | null = null;
    let keyboard = false;
    if (reading?.keyboard === true && doc.activeElement === reading.owner && focus === reading.source) {
      source = reading.source; keyboard = true;
    } else if (hovered?.matches(':hover')) source = hovered;
    // A pending hover already measures this same stationary pointer. Its callback reads
    // fresh geometry, so layout updates must not restart its elapsed rest time.
    if (source === null || !anchorVisible(source)) { hide(); return; }
    if (reading === null && opening !== undefined && !keyboard) return;
    hide();
    show(source, keyboard, reading?.source === source);
  }
  function scrolled(event: Event) {
    if (event.target instanceof Node && active?.tooltip.contains(event.target) === true) return;
    layoutChanged();
  }
  function restoreTab(element: HTMLElement) {
    if (!tabStops.delete(element)) return;
    if (element.getAttribute('tabindex') === '0') element.removeAttribute('tabindex');
  }
  function measure(element: HTMLElement) {
    if (textOverflows(element)) {
      if (tabStops.has(element) && (element.parentElement?.closest(CONTROLS) ?? null) !== null) restoreTab(element);
      if (keyboardOwner(element) === null) {
        element.tabIndex = 0;
        tabStops.add(element);
      }
    } else restoreTab(element);
  }
  const sizes = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver((entries) => {
    for (const entry of entries) if (entry.target instanceof HTMLElement) measure(entry.target);
    if (active !== null && !textOverflows(active.source)) hide();
  });
  function retire(element: HTMLElement) {
    if (!candidates.delete(element)) return;
    sizes?.unobserve(element);
    restoreTab(element);
  }
  function scan(root: HTMLElement) {
    const elements = [root, ...Array.from(root.querySelectorAll('*'))];
    // Text-free icons cannot supply a full-text hint. Find potential values without asking
    // layout styles or walking each ancestor's complete text repeatedly.
    const withText = new Set<Element>();
    const mark = (start: Element | null) => {
      for (let at = start; at !== null && !withText.has(at); at = at.parentElement) {
        withText.add(at);
        if (at === root) break;
      }
    };
    // Links and controls already receive focus. Their hints are read on focus or hover
    // and observed while open; only standalone labels need a keyboard stop discovered here.
    // A control's own words and value make no standalone label of the elements around it
    // either: focus on the control finds a clipping ancestor through the same delegation.
    const inControl = new Set<Element>(root.querySelectorAll(CONTROLS));
    if (root.closest(CONTROLS) !== null) inControl.add(root);
    for (const element of elements) {
      if (element.parentElement && inControl.has(element.parentElement)) inControl.add(element);
      // Shadow hosts can render values without light-DOM text.
      if (element instanceof HTMLElement && !inControl.has(element) && element.shadowRoot !== null) mark(element);
    }
    const texts = doc.createTreeWalker(root, NodeFilter.SHOW_TEXT);
    for (let text = texts.nextNode(); text !== null; text = texts.nextNode()) {
      if (text.parentElement !== null && !inControl.has(text.parentElement)) mark(text.parentElement);
    }
    // Only an element that a loaded rule or its own style lets shorten text is asked for its style;
    // a shadow host can take a rule from its own root, and is always asked.
    const ruled = clippingSelector(doc);
    for (const element of elements) {
      if (!(element instanceof HTMLElement) || (inControl.has(element) && !candidates.has(element))) continue;
      if (!withText.has(element) && !candidates.has(element) && !element.hasAttribute('data-overflow-text') && !element.hasAttribute('title')) continue;
      const mayClip = ruled === null || element.shadowRoot !== null || (element.hasAttribute('style') && declaresClipping(element.style))
        || (ruled !== '' && element.matches(ruled));
      const wanted = (mayClip && clipsText(getComputedStyle(element))) || element.hasAttribute('data-overflow-text') || (element.hasAttribute('title') && renderedText(element).includes('…'));
      if (!wanted && !candidates.has(element)) continue;
      if (element.closest(EXCLUDED) !== null || renderedText(element).trim() === '') continue;
      if (wanted) {
        if (!candidates.has(element)) { candidates.add(element); sizes?.observe(element); }
        measure(element);
      } else if (candidates.delete(element)) { sizes?.unobserve(element); restoreTab(element); }
    }
  }
  function schedule(root: HTMLElement) {
    dirty.add(root);
    if (frame !== null || later !== undefined) return;
    // The scan reads the styles of what a frame has put on the screen and nothing waits for its result: it runs in the task after
    // that frame was drawn, not before it, where it held the frame back by as long as it took.
    frame = view.requestAnimationFrame(() => {
      frame = null;
      later = view.setTimeout(() => { later = undefined; scanDirty(); }, 0);
    });
  }
  function scanDirty() {
    const roots = [...dirty];
    dirty.clear();
    if (roots.includes(doc.body)) {
      // Full document/layout scans also reconcile values moved outside the observed subtree.
      for (const element of candidates) if (!element.isConnected) retire(element);
      removed.clear();
    } else if (removed.size > 0) {
      const pending = [...removed];
      const seen = new Set<Element>();
      removed.clear();
      for (let element = pending.pop(); element !== undefined; element = pending.pop()) {
        if (seen.has(element)) continue;
        seen.add(element);
        // A node moved within the document keeps its observation and keyboard stop.
        if (element.isConnected) continue;
        if (element instanceof HTMLElement) retire(element);
        for (const child of element.children) pending.push(child);
      }
    }
    for (const root of roots) if (root.isConnected && !roots.some((other) => other !== root && other.contains(root))) scan(root);
    if (active !== null && (!active.source.isConnected || !textOverflows(active.source))) hide();
    else if (active !== null) show(active.source, active.keyboard);
  }
  const mutations = new MutationObserver((records) => {
    for (const record of records) {
      const root = record.target instanceof HTMLElement ? record.target : record.target.parentElement;
      if (root?.closest('[role="tooltip"],[data-tooltip-content]') !== null) continue;
      // The fallback's own portal must not trigger a scan of the application.
      if (record.type === 'childList' && [...Array.from(record.addedNodes), ...Array.from(record.removedNodes)].every((node) => node instanceof HTMLElement && node.hasAttribute('data-overflow-tooltip'))) continue;
      if (record.type === 'childList') for (const node of record.removedNodes) if (node instanceof Element) removed.add(node);
      schedule(root);
    }
  });
  function resized() { layoutChanged(); schedule(doc.body); }
  const forgetCovered = onPromptOpened(() => { pointer = null; focus = null; hide(); });
  const fontOwner: { fonts?: FontFaceSet } = doc;
  const fonts = fontOwner.fonts;
  doc.addEventListener('pointerover', over);
  doc.addEventListener('pointerout', out);
  doc.addEventListener('focusin', focused);
  doc.addEventListener('focusout', blurred);
  view.addEventListener('keydown', key, true);
  doc.addEventListener('pointerdown', hide);
  doc.addEventListener('scroll', scrolled, true);
  view.addEventListener('resize', resized);
  fonts?.addEventListener('loadingdone', resized);
  mutations.observe(doc.body, { subtree: true, childList: true, characterData: true, attributes: true, attributeFilter: ['class', 'style', 'hidden', 'title', 'data-overflow-text'] });
  scan(doc.body);

  const installation: Installation = { users: 1, dispose: () => {
    forgetCovered();
    hide();
    if (frame !== null) view.cancelAnimationFrame(frame);
    view.clearTimeout(later);
    mutations.disconnect();
    sizes?.disconnect();
    for (const element of tabStops) restoreTab(element);
    doc.removeEventListener('pointerover', over);
    doc.removeEventListener('pointerout', out);
    doc.removeEventListener('focusin', focused);
    doc.removeEventListener('focusout', blurred);
    view.removeEventListener('keydown', key, true);
    doc.removeEventListener('pointerdown', hide);
    doc.removeEventListener('scroll', scrolled, true);
    view.removeEventListener('resize', resized);
    fonts?.removeEventListener('loadingdone', resized);
  } };
  installed.set(doc, installation);
  return () => release(doc, installation);
}

function release(doc: Document, installation: Installation) {
  installation.users -= 1;
  if (installation.users !== 0) return;
  installation.dispose();
  installed.delete(doc);
}
