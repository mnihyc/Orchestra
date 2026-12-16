/** Shared Combobox component (forms); primitives are wrapped here.
 *
 * One thing picked out of a list that follows what is typed: a person, a group, a role. The list is the
 * caller's (it may come from the server as the field is typed in), is drawn in groups under their
 * names, and stays in reach of the arrow keys even for what cannot be chosen, with the reason under
 * it. Enter chooses the one in front, Escape puts the list away, Page Up and Page Down move a page,
 * and the field keeps the keyboard throughout.
 *
 * As a quick pick does: a field that holds a choice (`initialActiveValue`) opens on it and marks it, and
 * keeps its own placeholder (what to type) in the open field; a row that can be chosen is one line, its
 * name with its one fact beside it; an inspection card opens when the person moves to a row, not by itself.
 */
import { Check, LoaderCircle } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { Popover as Primitive } from 'radix-ui';
import { usePromptCovered } from '@/ui/PromptScope';
import { type ComponentProps, type KeyboardEvent, type ReactNode, useCallback, useEffect, useId, useLayoutEffect, useRef, useState } from 'react';

import { Choice, type ChoiceHelp } from '@/ui/Choice';
import { cx } from '@/ui/cx';
import { isComposing } from '@/lib/shortcuts';
import { useReadProgress } from '@/lib/useReadProgress';
import { ChoiceCard, ChoiceInspection, type CardController, type CardPreview } from '@/ui/DetailCard';
import { EmptyState } from '@/ui/EmptyState';
import { Field, type FieldSlots } from '@/ui/Field';
import { InheritedChoiceLabel, type ChoiceInheritance } from '@/ui/InheritedChoice';
import { fieldBoxClasses } from '@/ui/Input';
import { FLOATING_MIN_ROWS } from '@/ui/floating';
import { placeStyle, useLayerRoom } from '@/ui/layerRoom';
import { cardClasses, floatingAttachment, floatingClasses } from '@/ui/Popover';
import { AUTOMATIC_FOCUS } from '@/ui/focus';

export interface ComboboxOption<Value extends string> {
  value: Value;
  /** What the choice is, as it is drawn. */
  label: ReactNode;
  /** The same in plain text, for a screen reader. */
  text: string;
  /** The original complete name when the caller supplies a shortened label. */
  fullLabel?: string;
  /** The row's one quiet fact, beside the name; under it, as the reason, where the row cannot be chosen. */
  description?: ReactNode;
  /** Related chips remain outside the row's selectable control. */
  accessory?: ReactNode;
  /** A mark before the name: an avatar, an icon. */
  icon?: ReactNode;
  /** Why it cannot be chosen; the option is then shown quietly with these words. */
  disabled?: string | boolean;
  /** Opens guidance without committing this option. */
  help?: ChoiceHelp;
  /** Inspects the highlighted option while the input keeps the keyboard. */
  preview?: CardPreview;
}

export interface ComboboxGroup<Value extends string> {
  id: string;
  /** Names the group above its options. */
  label: string;
  /** Optional group controls stay outside the selectable row sequence. */
  heading?: ReactNode;
  collapsed?: boolean;
  options: readonly ComboboxOption<Value>[];
}

export interface ComboboxProps<Value extends string> extends FieldSlots {
  inheritance?: ChoiceInheritance | undefined;
  /** An action inside the input's end, using the same placement as Input.trailing. */
  trailing?: ReactNode;
  /** Caller-owned paging/recovery actions; never selectable entity options. */
  footer?: ReactNode;
  /** Read-only facts share this opening and its available scrolling room. */
  facts?: ReactNode;
  /** What the whole list is about, said once under it. It keeps its room while the list scrolls, so it is never cut. */
  about?: ReactNode;
  /** What is typed. */
  query: string;
  onQueryChange: (query: string) => void;
  /** A native address can be confirmed even when this page offers no matching option. */
  onConfirmQuery?: (() => void) | undefined;
  /** The chosen name while the list is closed; opening leaves the search free to type into. */
  displayValue?: string;
  /** A styled committed label; the input retains its plain accessible value. */
  displayContent?: ReactNode;
  /** Full text behind an explicitly shortened committed label, for the existing overflow tooltip. */
  displayFullValue?: string;
  /** Complete-choice fields start on the committed choice, which their list marks; typing still starts at the first match. */
  initialActiveValue?: Value;
  groups: readonly ComboboxGroup<Value>[];
  onSelect: (option: ComboboxOption<Value>) => void;
  /** Folder fields complete the highlighted child with Tab or Right while retaining input focus. */
  onComplete?: (option: ComboboxOption<Value>) => void;
  /** Lazy readers run only while the input's suggestion list is open. */
  onOpenChange?: (open: boolean) => void;
  /** Place related controls on a second line spanning the option width. */
  accessoryBelow?: boolean;
  /** A complete-choice field can reopen after a refused write. Omitted keeps ordinary focus-owned behavior. */
  open?: boolean;
  /** Navigation can move focus to the chosen destination after the list has closed. */
  onCloseAutoFocus?: ComponentProps<typeof Primitive.Content>['onCloseAutoFocus'];
  /** The list is on its way. */
  loading?: boolean;
  /** What the list says when nothing matches what is typed. */
  empty?: ReactNode;
  /** The fewest characters typed before the list opens. */
  minChars?: number;
  /** How many rows the popup shows before it looks for more room on the other side of the field. */
  minRows?: number;
  placeholder?: string;
  disabled?: boolean;
  /** Match compact existing toolbar fields without changing ordinary form inputs. */
  size?: 'sm' | 'md';
  id?: string;
  fieldClassName?: string;
  className?: string;
}

/** The gap between the field and its popup. */
const POPUP_GAP = 4;
/** The rows Page Up and Page Down move where the list's own height cannot be measured. */
const PAGE_ROWS = 10;
const BROWSE_KEYS = ['ArrowDown', 'ArrowUp', 'Home', 'End', 'PageDown', 'PageUp'];

/** Change only the measured popup viewport; no ancestor scrolling or React state mutation. */
function revealOption(viewport: HTMLElement, option: HTMLElement, secondary: HTMLElement | null) {
  const frame = viewport.getBoundingClientRect(), row = option.getBoundingClientRect();
  // The existing rise-in animation scales the popup. Scroll offsets stay in unscaled CSS pixels.
  const scale = frame.height / viewport.offsetHeight;
  if (scale <= 0) return;
  const top = frame.top + viewport.clientTop * scale, bottom = top + viewport.clientHeight * scale;
  const rowBottom = secondary?.getBoundingClientRect().bottom ?? row.bottom;
  if (row.top < top) viewport.scrollTop += (row.top - top) / scale;
  else if (rowBottom > bottom) viewport.scrollTop += Math.min(row.top - top, rowBottom - bottom) / scale;
}

export function Combobox<Value extends string>({ inheritance, ...props }: ComboboxProps<Value>) {
  if (inheritance === undefined) return <ComboboxField {...props} />;
  // Encode only popup identities; neither this choice nor these identities reach a value writer.
  const options = new Map<string, ComboboxOption<Value>>(props.groups.flatMap((group) => group.options.map((option) => [`value:${option.value}`, option] as const)));
  // The field marks the inherited row as it marks any current choice.
  const inherited: ComboboxOption<string> = { value: 'inherit', text: inheritance.label, label: <InheritedChoiceLabel choice={inheritance} /> };
  return <ComboboxField<string> {...props}
    knownChoice={inherited}
    displayValue={inheritance.selected ? inheritance.label : props.displayValue}
    displayContent={inheritance.selected ? <InheritedChoiceLabel choice={inheritance} /> : props.displayContent}
    initialActiveValue={inheritance.selected ? 'inherit' : props.initialActiveValue === undefined ? undefined : `value:${props.initialActiveValue}`}
    groups={[{ id: 'inherit', label: '', options: [inherited] }, ...props.groups.map((group) => ({ ...group, options: group.options.map((option) => ({ ...option, value: `value:${option.value}` })) }))]}
    onComplete={props.onComplete === undefined ? undefined : (option) => { const current = options.get(option.value); if (current !== undefined) props.onComplete?.(current); }}
    onSelect={(option) => {
      if (option.value === 'inherit') { inheritance.onSelect(); props.onQueryChange(''); }
      else { const current = options.get(option.value); if (current !== undefined) props.onSelect(current); }
    }} />;
}

function ComboboxField<Value extends string>({
  trailing,
  footer,
  facts,
  about,
  query,
  onQueryChange,
  onConfirmQuery,
  displayValue,
  displayContent,
  displayFullValue,
  initialActiveValue,
  groups,
  onSelect,
  onComplete,
  onOpenChange,
  open: requestedOpen,
  accessoryBelow = false,
  onCloseAutoFocus,
  loading = false,
  empty,
  minChars = 0,
  minRows = FLOATING_MIN_ROWS,
  placeholder,
  disabled = false,
  size = 'md',
  label,
  optional,
  hint,
  error,
  hideLabel,
  aside,
  help,
  id,
  fieldClassName,
  className,
  knownChoice,
}: ComboboxProps<Value> & { knownChoice?: ComboboxOption<Value> }) {
  const slow = useReadProgress(loading);
  const { t } = useTranslation();
  const covered = usePromptCovered();
  const listId = useId();
  const [focused, setFocused] = useState(false);
  const [dismissed, setDismissed] = useState(false);
  const [active, setActive] = useState<number | null>(null);
  const [touchPreview, setTouchPreview] = useState(false);
  // The highlighted row's inspection card follows the keyboard once the person moves through the list; opening shows the rows alone.
  const [browsing, setBrowsing] = useState(false);
  const input = useRef<HTMLInputElement>(null);
  const anchor = useRef<HTMLDivElement>(null);
  const content = useRef<HTMLDivElement>(null);
  const previewCard = useRef<CardController>(null);
  // State signals replacement; the mutable DOM node stays only in its ref.
  const [contentVersion, setContentVersion] = useState(0);
  const attachContent = useCallback((node: HTMLDivElement | null) => {
    if (content.current === node) return;
    content.current = node;
    setContentVersion((version) => version + 1);
  }, []);
  const restoringInput = useRef(false);
  const footerFocus = useRef(false);

  const asked = query.trim().length >= minChars;
  const offered = asked ? groups : [];
  const flat = offered.flatMap((group) => group.collapsed === true ? [] : group.options);
  const open = (requestedOpen ?? (focused && !dismissed)) && !disabled;
  const optionId = (index: number) => `${listId}-option-${index}`;
  const initial = initialActiveValue === undefined ? 0 : Math.max(0, flat.findIndex((option) => option.value === initialActiveValue));
  const current = Math.min(active ?? initial, Math.max(0, flat.length - 1));
  const activeHelp = flat[current]?.help;
  const hasGuides = flat.some((option) => option.help !== undefined);
  const hasActions = asked && footer !== undefined && footer !== null && footer !== false;
  const hasFacts = asked && facts !== undefined && facts !== null && facts !== false;
  const hasFooter = hasActions || hasFacts;
  const hasPreviews = flat.some((option) => option.preview !== undefined);
  const hasGroupControls = offered.some((group) => group.heading !== undefined);
  const hasAccessories = flat.some((option) => option.accessory !== undefined);
  const hasControls = hasGuides || hasFooter || hasPreviews || hasGroupControls || hasAccessories;
  const inPreview = (target: EventTarget | null) => target instanceof Element && target.closest('[data-choice-preview]')?.getAttribute('data-choice-preview') === listId;
  /** A card opened from a control inside the list (a folder browser from its foot) lives in its own portal; focus there is still the list's. */
  const inOwnLayer = (target: EventTarget | null) => {
    let layer = target instanceof Element ? target.closest('[role="dialog"][id]') : null;
    while (layer !== null && content.current !== null) {
      if (content.current.contains(layer)) return true;
      const opener = Array.from(document.querySelectorAll('[aria-controls]')).find((node) => node.getAttribute('aria-controls') === layer?.id);
      if (opener === undefined) return false;
      if (content.current.contains(opener)) return true;
      layer = opener.closest('[role="dialog"][id]');
    }
    return false;
  };
  const guides = flat.flatMap((option, at) => {
    const help = option.help;
    return help !== undefined && (at === current || option.disabled === true || typeof option.disabled === 'string') ? [{ option, help }] : [];
  });

  const requestOpen = (next: boolean) => {
    setDismissed(!next);
    if (!next && initialActiveValue !== undefined) setActive(null);
    if (!next) setBrowsing(false);
    if (requestedOpen !== undefined) onOpenChange?.(next);
  };
  /** The rows one page of the list holds, as it is drawn now. */
  const pageRows = () => {
    const popup = content.current;
    const list = popup === null ? null : hasControls ? popup.querySelector<HTMLElement>('[data-combobox-options]') : popup;
    const row = list?.querySelector<HTMLElement>('[role="option"]');
    const viewport = hasFooter ? list : popup;
    const height = row?.offsetHeight ?? 0, room = viewport?.clientHeight ?? 0;
    return height > 0 && room > 0 ? Math.max(1, Math.floor(room / height) - 1) : PAGE_ROWS;
  };

  // Existing lazy readers observe focus-owned visibility. Controlled callers
  // receive explicit requests instead; echoing their props would close a retry
  // while its previous mutation is still pending.
  useEffect(() => {
    if (requestedOpen === undefined) onOpenChange?.(open && asked && !covered);
  }, [requestedOpen, open, asked, covered, onOpenChange]);

  useEffect(() => {
    if (requestedOpen === true && !disabled && !covered) input.current?.focus();
  }, [requestedOpen, disabled, covered]);

  const revealCurrent = useCallback(() => {
    if (!open || covered) return;
    const popup = content.current;
    if (popup === null) return;
    if (popup.ownerDocument.activeElement !== input.current) return;
    const list = hasControls ? popup.querySelector<HTMLElement>('[data-combobox-options]') : popup;
    const option = list?.querySelector<HTMLElement>('[role="option"][aria-selected="true"]');
    const viewport = hasFooter ? list : popup;
    if (option === null || option === undefined || viewport === null || viewport.clientHeight === 0 || viewport.offsetHeight === 0) return;
    const secondary = accessoryBelow ? option.ownerDocument.getElementById(`${option.id}-secondary`) : null;
    revealOption(viewport, option, secondary);
  }, [open, covered, hasFooter, hasControls, accessoryBelow]);

  // Portal mount and Popper's available-height constraint settle after the input opens.
  // Observe the actual local viewport/list, including later wrapping or paging, without moving ancestors.
  useLayoutEffect(() => {
    if (!open || covered) return;
    const popup = content.current;
    if (popup === null) return;
    const list = hasControls ? popup.querySelector<HTMLElement>('[data-combobox-options]') : popup;
    const viewport = hasFooter ? list : popup;
    if (list === null || viewport === null) return;
    let live = true;
    const reveal = () => { if (live) revealCurrent(); };
    const observer = typeof ResizeObserver === 'undefined' ? null : new ResizeObserver(reveal);
    observer?.observe(viewport);
    if (list !== viewport) observer?.observe(list);
    for (const group of Array.from(list.children)) observer?.observe(group);
    reveal();
    return () => { live = false; observer?.disconnect(); };
  }, [open, covered, contentVersion, hasFooter, hasControls, current, query, groups, revealCurrent]);

  // Finishing or restarting a page can remove its focused footer action.
  useLayoutEffect(()=>{
    const popup=content.current;
    if(!open||covered||!footerFocus.current||popup===null)return;
    const foot=popup.querySelector('[data-combobox-footer]');
    if(foot?.contains(popup.ownerDocument.activeElement))return;
    restoringInput.current=true;input.current?.focus();restoringInput.current=false;
    footerFocus.current=false;
  },[open,covered,footer,contentVersion]);

  // The side and the height follow the room for the content the popup has now, not the content it opened with; a field low in a
  // dialog rises in the dialog's body to list below it rather than over the dialog's title.
  const { place, attach: attachRoom } = useLayerRoom({ shown: open && !covered, anchor, watch: groups, gap: POPUP_GAP, rows: minRows, rise: true });
  const attachPopup = useCallback((node: HTMLDivElement | null) => { attachContent(node); attachRoom(node); }, [attachContent, attachRoom]);

  const choose = (option: ComboboxOption<Value>) => {
    if (disabled || loading && option !== knownChoice) return;
    if (option.disabled === true || typeof option.disabled === 'string') return;
    onSelect(option);
    requestOpen(false);
  };

  const openGuide = (guide: ChoiceHelp) => {
    requestOpen(false);
    guide.onOpen();
  };
  const guideKey = (event: KeyboardEvent<HTMLElement>): boolean => {
    if (!open || !hasControls) return false;
    if (event.key === 'F1' && activeHelp !== undefined) {
      event.preventDefault(); event.stopPropagation(); openGuide(activeHelp); return true;
    }
    if (event.key === 'Tab' && (guides.length > 0 || hasFooter || hasPreviews || hasGroupControls || hasAccessories)) {
      // Paging and guidance keep their existing Tab order. Right Arrow always reaches inspection;
      // a picker without those controls also exposes the highlighted row's inspector through Tab.
      const buttons = Array.from(content.current?.querySelectorAll<HTMLElement>(hasGroupControls || hasAccessories ? `[data-combobox-group-heading] button:not([disabled]), [data-combobox-group-heading] a[href], [data-choice-help], [data-choice-accessory] button:not([disabled]), [data-choice-accessory] a[href], [data-choice-description] a[href], [data-choice-description] button:not([disabled]), [data-choice-for="${optionId(current)}"], :is([data-combobox-footer],[data-combobox-facts]) button:not([disabled]), :is([data-combobox-footer],[data-combobox-facts]) a[href], :is([data-combobox-footer],[data-combobox-facts]) [tabindex="0"]` : hasFooter
        ? '[data-choice-help], :is([data-combobox-footer],[data-combobox-facts]) button:not([disabled]), :is([data-combobox-footer],[data-combobox-facts]) a[href], :is([data-combobox-footer],[data-combobox-facts]) [tabindex="0"]'
        : guides.length > 0 ? '[data-choice-help]' : `[data-choice-for="${optionId(current)}"]`) ?? []);
      if (buttons.length === 0) return false;
      const at = buttons.findIndex((button) => button === event.target);
      const next = at < 0 ? event.shiftKey ? buttons.at(-1) : buttons[0] : buttons[at + (event.shiftKey ? -1 : 1)];
      event.preventDefault();
      if (next === undefined) input.current?.focus(); else next.focus();
      return true;
    }
    return false;
  };
  const press = (event: KeyboardEvent<HTMLInputElement>) => {
    if (isComposing(event.nativeEvent)) return;
    const complete = onComplete !== undefined && open && !loading && !event.shiftKey
      && !event.ctrlKey && !event.altKey && !event.metaKey && (event.key === 'Tab' || event.key === 'ArrowRight')
      && event.currentTarget.selectionStart === event.currentTarget.value.length
      && event.currentTarget.selectionEnd === event.currentTarget.value.length;
    const option = flat[current];
    if (complete && option !== undefined && option.disabled !== true && typeof option.disabled !== 'string') {
      event.preventDefault(); event.stopPropagation(); onComplete(option); setActive(0); requestOpen(true); return;
    }
    if (['ArrowDown', 'ArrowUp', 'Home', 'End', 'ArrowRight', 'PageDown', 'PageUp'].includes(event.key)) setTouchPreview(false);
    if (guideKey(event)) return;
    if (BROWSE_KEYS.includes(event.key) && (open || event.key === 'ArrowDown' || event.key === 'ArrowUp')) setBrowsing(true);
    switch (event.key) {
      case 'ArrowRight':
        if (open && query === '' && flat[current]?.preview !== undefined) { event.preventDefault(); previewCard.current?.keep(); }
        break;
      case 'ArrowDown':
        event.preventDefault();
        requestOpen(true);
        setActive(flat.length === 0 ? 0 : (current + 1) % flat.length);
        break;
      case 'ArrowUp':
        event.preventDefault();
        requestOpen(true);
        setActive(flat.length === 0 ? 0 : (current - 1 + flat.length) % flat.length);
        break;
      case 'Enter': {
        const option = flat[current];
        if (open) {
          event.preventDefault();
          if (option !== undefined) choose(option);
          else if (!event.nativeEvent.isComposing) onConfirmQuery?.();
        }
        break;
      }
      case 'Home':
      case 'End':
        if (open) {
          event.preventDefault();
          setActive(event.key === 'Home' ? 0 : Math.max(0, flat.length - 1));
        }
        break;
      case 'PageDown':
      case 'PageUp':
        if (open && flat.length > 0) {
          event.preventDefault();
          const step = pageRows();
          setActive(event.key === 'PageDown' ? Math.min(flat.length - 1, current + step) : Math.max(0, current - step));
        }
        break;
      case 'Escape':
        if (open) {
          // The list goes, and not the dialog the field stands in.
          event.preventDefault();
          event.stopPropagation();
          requestOpen(false);
        }
        break;
      default:
    }
  };

  // Where each group begins in the one list the arrow keys go through.
  const starts = groups.map((_, at) => groups.slice(0, at).reduce((sum, earlier) => sum + (earlier.collapsed === true ? 0 : earlier.options.length), 0));
  return (
    <Field label={label} optional={optional} hint={hint} error={error} hideLabel={hideLabel} aside={aside} help={help} className={fieldClassName} id={id}>
      {(control) => (
        <Primitive.Root open={open} onOpenChange={(next) => !next && requestOpen(false)}>
          <Primitive.Anchor data-floating-anchor asChild>
            <div ref={anchor} className="relative">
              <input
                {...control}
                ref={input}
                type="text"
                role="combobox"
                aria-expanded={open}
                aria-controls={open ? hasControls ? `${listId}-popup` : listId : undefined}
                aria-autocomplete="list"
                aria-haspopup={hasControls ? 'dialog' : 'listbox'}
                aria-activedescendant={open && flat.length > 0 ? optionId(current) : undefined}
                aria-keyshortcuts={open && activeHelp !== undefined ? 'F1' : undefined}
                autoComplete="off"
                spellCheck={false}
                disabled={disabled}
                placeholder={placeholder}
                value={open ? query : displayValue ?? query}
                data-overflow-text={open ? undefined : displayFullValue}
                className={cx(fieldBoxClasses, !open && 'truncate', size === 'sm' && 'h-(--control-sm) px-2 text-sm',
                  !open && displayContent !== undefined && 'text-transparent!',
                  (loading || trailing !== undefined) && 'pr-10',
                  loading && trailing !== undefined && 'pr-[calc(var(--control-sm)+2.5rem)]', className)}
                onChange={(event) => {
                  onQueryChange(event.target.value);
                  requestOpen(true);
                  setActive(0);
                }}
                onFocus={(event) => {
                  footerFocus.current = false;
                  setFocused(true);
                  if (event.currentTarget.hasAttribute(AUTOMATIC_FOCUS)) requestOpen(false);
                  else if (!restoringInput.current) requestOpen(true);
                  revealCurrent();
                }}
                onBlur={(event) => {
                  if (hasControls && (inPreview(event.relatedTarget) || inOwnLayer(event.relatedTarget) || event.relatedTarget instanceof Node && content.current?.contains(event.relatedTarget))) return;
                  setFocused(false);
                  if (requestedOpen !== undefined) requestOpen(false);
                }}
                onClick={() => requestOpen(true)}
                onPointerDown={(event) => setTouchPreview(event.pointerType === 'touch')}
                onKeyDown={press}
              />
              {!open && displayContent !== undefined && <span aria-hidden className={cx('pointer-events-none absolute inset-y-0 left-3 right-3 flex min-w-0 items-center overflow-hidden text-base text-text', size === 'sm' && 'left-2 right-2 text-sm')}>{displayContent}</span>}
              {slow && <LoaderCircle className={cx('absolute top-1/2 -translate-y-1/2 animate-spin text-text-subtle',
                // Shift the existing spinner slot by the trailing action's standard control width.
                trailing === undefined ? 'right-3' : 'right-[calc(var(--control-sm)+0.75rem)]')} aria-hidden />}
              {trailing !== undefined && <div className="absolute inset-y-0 right-1 flex items-center">{trailing}</div>}
            </div>
          </Primitive.Anchor>
          <Primitive.Portal>
            <Primitive.Content
              ref={attachPopup}
              id={hasControls ? `${listId}-popup` : listId}
              role={hasControls ? 'dialog' : 'listbox'}
              aria-label={typeof label === 'string' ? label : undefined}
              aria-busy={!hasControls && loading || undefined}
              style={covered ? { display: 'none' } : placeStyle(place)}
              side={place.side}
              align="start"
              sideOffset={POPUP_GAP}
              collisionPadding={8} {...floatingAttachment}
              // Options keep focus in the input; optional guide buttons are reached with Tab.
              onOpenAutoFocus={(event) => event.preventDefault()}
              onCloseAutoFocus={(event) => {
                onCloseAutoFocus?.(event);
                if (!event.defaultPrevented) {
                  event.preventDefault();
                  if (footerFocus.current) {
                    restoringInput.current = true; input.current?.focus(); restoringInput.current = false;
                  }
                }
                footerFocus.current = false;
              }}
              onFocusCapture={(event) => {
                if (hasFooter) footerFocus.current = event.target instanceof Element && event.target.closest('[data-combobox-footer], [data-combobox-facts]') !== null;
              }}
              onBlur={(event) => {
                if (!hasControls || inPreview(event.relatedTarget) || inOwnLayer(event.relatedTarget) || event.relatedTarget === input.current || event.relatedTarget instanceof Node && event.currentTarget.contains(event.relatedTarget)) return;
                if (event.relatedTarget instanceof Node) footerFocus.current = false;
                setFocused(false); requestOpen(false);
              }}
              onKeyDownCapture={(event) => {
                // Radix's looping FocusScope also handles Tab on this element.
                // Consume our explicit input/control cycle before its bubble handler.
                if (guideKey(event)) event.stopPropagation();
              }}
              onKeyDown={(event) => {
                if (hasControls && event.key === 'Escape') {
                  event.preventDefault(); event.stopPropagation(); requestOpen(false);
                  restoringInput.current = true; input.current?.focus(); restoringInput.current = false;
                }
              }}
              // A press on the field is the field's own; the list closes on a press anywhere else.
              onInteractOutside={(event) => {
                if (inPreview(event.target) || (event.target as Element | null)?.closest('input[role="combobox"]')) event.preventDefault();
                else footerFocus.current = false;
              }}
              className={cx(
                // At least as wide as its field, as a quick pick is, so that a row of a wide field does not wrap over lines; never wider than the screen.
                'relative z-(--layer-dropdown) [--floating-width:max(var(--menu-max-width),var(--radix-popper-anchor-width))] w-(--floating-width) min-w-[min(var(--radix-popper-anchor-width),calc(100dvw-var(--spacing-4)))] animate-rise-in p-1 text-base text-text',
                floatingClasses,
                hasFooter ? 'flex flex-col overflow-hidden' : 'overflow-y-auto',
                cardClasses,
              )}
            >
              <ChoiceInspection><div data-combobox-options {...(hasControls ? { id: listId, ...(!hasGroupControls && !hasAccessories ? { role: 'listbox', 'aria-label': typeof label === 'string' ? label : undefined, 'aria-busy': loading || undefined } : {}) } : {})}
                className={hasFooter ? 'min-h-0 overflow-y-auto' : undefined}>
                {!asked && <p className="px-2 py-1 text-sm text-text-muted">{t('ui.combobox.minimumQuery', { count: minChars })}</p>}
                {offered.map((group, at) => {
                  if (group.options.length === 0 && group.heading === undefined) return null;
                  const options = group.collapsed === true ? [] : group.options;
                  const rowActions = options.some((option) => option.accessory !== undefined);
                  const stacked = rowActions && accessoryBelow;
                  const tracks = stacked ? 2 : 1;
                  const nameRow = (position: number) => position * tracks + 1;
                  const list = (hasGroupControls || hasAccessories) && group.collapsed !== true;
                  return <div key={group.id} {...(group.label === '' ? {} : { role: 'group', 'aria-label': group.label })}>
                    {group.heading !== undefined ? <div data-combobox-group-heading className="px-1">{group.heading}</div> : group.label !== '' && <div aria-hidden className="px-2 py-1 text-xs font-medium text-text-subtle">
                      {group.label}
                    </div>}
                    {/* Native descendants keep every listbox reader on the same option tree.
                        A shared subgrid aligns sibling actions without putting controls in that tree. */}
                    <div className={rowActions ? cx('grid', stacked ? 'grid-cols-1' : 'grid-cols-[minmax(0,1fr)_auto] gap-x-1.5') : undefined}
                      style={rowActions ? { gridTemplateRows: `repeat(${options.length * tracks}, auto)` } : undefined}>
                      <div {...(list ? { role: 'listbox', 'aria-label': typeof label !== 'string' ? group.label : offered.length === 1 || group.label === '' ? label : `${label} · ${group.label}`, 'aria-busy': loading || undefined } : {})}
                        className={rowActions ? 'grid min-w-0 grid-cols-subgrid grid-rows-subgrid' : undefined}
                        // Placed as explicitly as the actions beside it: an auto-placed list would step aside from the first action's cell.
                        style={rowActions ? { gridRow: `1 / span ${options.length * tracks}`, gridColumn: stacked ? '1' : '1 / span 2' } : undefined}>
                        {options.map((option, position) => {
                          const mine = (starts[at] ?? 0) + position;
                          const refused = option.disabled === true || typeof option.disabled === 'string';
                          const off = loading || refused;
                          const now = initialActiveValue !== undefined && option.value === initialActiveValue;
                          const row = <Choice presentation="picker" key={option.value} name={option.preview?.renderName === undefined ? option.fullLabel === undefined ? option.label : <span data-overflow-text={option.fullLabel}>{option.label}</span> : option.preview.renderName(option.label)} description={typeof option.disabled === 'string' ? option.disabled : option.description} compact inline={!refused} reason={refused}>
                            {(content, words) => <ChoiceCard preview={option.preview} active={mine === current && open && !touchPreview && browsing} controller={mine === current ? previewCard : undefined} owner={listId} returnFocus={() => { restoringInput.current = true; input.current?.focus(); restoringInput.current = false; }}><div
                              {...words}
                              // A related chip beside or under the row (its owner, say) is read with it, after its facts.
                              aria-describedby={option.accessory !== undefined
                                ? [words['aria-describedby'], `${optionId(mine)}-secondary`].filter(Boolean).join(' ') : words['aria-describedby']}
                              id={optionId(mine)}
                              role="option"
                              aria-selected={mine === current}
                              aria-current={now || undefined}
                              aria-disabled={off || undefined}
                              onMouseDown={(event) => { if (!(event.target instanceof Element && event.target.closest('a[href],button,[data-choice-inspection]'))) event.preventDefault(); }}
                              onClick={(event) => { if (!(event.target instanceof Element && event.target.closest('a[href],button,[data-choice-inspection]'))) choose(option); }}
                              onMouseMove={() => setActive(mine)}
                              onPointerMove={(event) => { if (event.pointerType !== 'touch') setTouchPreview(false); }}
                              className={cx(
                                'choice-option flex min-h-8 min-w-0 flex-1 cursor-default items-center gap-2 rounded-sm px-2 py-1 select-none',
                                mine === current && 'bg-bg-muted',
                                off ? 'text-text-muted' : 'text-text',
                              )}
                            >
                              {/* A field that holds a choice marks it, in the column a select marks its own. */}
                              {initialActiveValue !== undefined && <span aria-hidden className="flex size-4 shrink-0 items-center justify-center text-accent-text">{now && <Check />}</span>}
                              {option.icon !== undefined && <span className="flex shrink-0 items-center text-text-muted">{option.icon}</span>}
                              {content}
                            </div></ChoiceCard>}
                          </Choice>;
                          return rowActions ? <div key={option.value} className="min-w-0 self-center" style={{ gridColumn: 1, gridRow: nameRow(position) }}>{row}</div> : row;
                        })}
                      </div>
                      {/* The rows' companions are a list of their own beside the options: each is read in its row's
                          place, so the same person's chip on two rows is one name in two rows, not two controls of one
                          name. The list has no box; its items stand in the shared grid. */}
                      {rowActions && <div role="list" className="contents">{options.map((option, position) => option.accessory === undefined ? null : <span key={option.value} role="listitem" data-choice-accessory
                        id={`${optionId((starts[at] ?? 0) + position)}-secondary`}
                        className={cx('inline-flex min-w-0 self-center', stacked ? 'ps-8 pe-2 pb-1' : 'max-w-32')}
                        style={{ gridColumn: stacked ? 1 : 2, gridRow: nameRow(position) + (stacked ? 1 : 0) }}>{option.accessory}</span>)}</div>}
                    </div>
                  </div>;
                })}
                {asked && flat.length === 0 && !groups.some((group)=>group.collapsed === true) && !loading && empty !== undefined && <EmptyState compact className="px-2" title={empty} />}
              </div>
              {guides.length > 0 && <div className={cx('flex flex-col gap-2 border-t border-border p-2', hasFooter && 'shrink-0')}>
                {guides.map(({ option, help: guide }) => <Choice presentation="picker" key={option.value} name={option.label} compact
                  help={{ ...guide, onOpen: () => openGuide(guide) }} />)}
              </div>}
              {asked && about !== undefined && about !== null && about !== false && about !== '' && <p data-combobox-about className="shrink-0 border-t border-border p-2 text-xs text-text-muted">{about}</p>}
              {hasActions && <div data-combobox-footer className="shrink-0 border-t border-border p-2">{footer}</div>}
              {hasFacts && <div data-combobox-facts className="min-h-0 shrink overflow-y-auto border-t border-border p-2">{facts}</div>}
              </ChoiceInspection>
            </Primitive.Content>
          </Primitive.Portal>
        </Primitive.Root>
      )}
    </Field>
  );
}
