/** What a dropdown's popup shows of its list, measured from the page: its box against its field's, and the rows inside it. */
import { expect, type Locator } from '@playwright/test';

export interface DropdownShown {
  popupTop: number; popupBottom: number; fieldTop: number; fieldBottom: number; screen: number;
  /** How wide the popup is, how wide the field it opened from (its whole frame, with its own buttons), and the screen. */
  popupWidth: number; fieldWidth: number; screenWidth: number;
  /** The options in the popup, and how many are wholly inside its scrolling part. */
  rows: number; whole: number;
  /** Whether the active option is wholly inside it. */
  active: boolean;
}

/** The popup of the combobox `field`, as it stands now. */
export async function dropdownShown(field: Locator): Promise<DropdownShown> {
  return field.evaluate((input) => {
    const popup = document.getElementById(input.getAttribute('aria-controls') ?? '');
    if (popup === null) throw new Error('The popup is not open');
    const popupBox = popup.getBoundingClientRect(), fieldBox = input.getBoundingClientRect();
    const frameBox = (input.closest('[data-floating-anchor]') ?? input).getBoundingClientRect();
    // With a footer the list scrolls inside the popup; without one the popup scrolls.
    const list = popup.querySelector<HTMLElement>('[data-combobox-footer]') === null ? popup : popup.querySelector<HTMLElement>('[data-combobox-options]') ?? popup;
    const frame = list.getBoundingClientRect();
    const rows = Array.from(popup.querySelectorAll<HTMLElement>('[role="option"]'));
    const inside = (element: Element) => { const box = element.getBoundingClientRect(); return box.top >= frame.top - 1 && box.bottom <= frame.bottom + 1; };
    return {
      popupTop: popupBox.top, popupBottom: popupBox.bottom, fieldTop: fieldBox.top, fieldBottom: fieldBox.bottom, screen: innerHeight,
      popupWidth: popupBox.width, fieldWidth: frameBox.width, screenWidth: document.documentElement.clientWidth,
      rows: rows.length, whole: rows.filter(inside).length, active: rows.filter((row) => row.getAttribute('aria-selected') === 'true').every(inside),
    };
  });
}

/** The room a popup promises (four rows, or its whole list), and the one thing it may never do: leave the screen, cover its field or cut its active row. */
export async function expectRoomKept(field: Locator, label: string, promised = 4): Promise<DropdownShown> {
  const shown = await dropdownShown(field);
  expect(shown.popupTop, `${label}: the popup stays on the screen`).toBeGreaterThanOrEqual(-1);
  expect(shown.popupBottom, `${label}: the popup stays on the screen`).toBeLessThanOrEqual(shown.screen + 1);
  expect(shown.popupBottom <= shown.fieldTop + 1 || shown.popupTop >= shown.fieldBottom - 1, `${label}: the popup does not cover its field`).toBe(true);
  expect(shown.whole, `${label}: the rows it promises are whole`).toBeGreaterThanOrEqual(Math.min(promised, shown.rows));
  expect(shown.active, `${label}: the active row is whole`).toBe(true);
  // As a quick pick is: at least as wide as its field, so that a row does not wrap where the field has room (the screen's edges aside).
  expect(shown.popupWidth, `${label}: the popup is as wide as its field`).toBeGreaterThanOrEqual(Math.min(shown.fieldWidth, shown.screenWidth - 16) - 1);
  return shown;
}

/** The list a chip of the composer or of a dialog opens (a dialog holding a menu of radio rows), measured as a dropdown's popup is. */
export async function pickListShown(trigger: Locator, popup: Locator): Promise<DropdownShown> {
  const frameBox = await trigger.evaluate((element) => { const box = element.getBoundingClientRect(); return { top: box.top, bottom: box.bottom, width: box.width }; });
  return popup.evaluate((element, field) => {
    const popupBox = element.getBoundingClientRect();
    const list = element.querySelector<HTMLElement>('[role="menu"]');
    if (list === null) throw new Error('The popup has no list');
    const frame = list.getBoundingClientRect();
    const rows = Array.from(list.querySelectorAll<HTMLElement>('[role="menuitemradio"]'));
    const inside = (row: Element) => { const box = row.getBoundingClientRect(); return box.top >= frame.top - 1 && box.bottom <= frame.bottom + 1; };
    const focused = rows.filter((row) => row === document.activeElement);
    return {
      popupTop: popupBox.top, popupBottom: popupBox.bottom, fieldTop: field.top, fieldBottom: field.bottom, screen: innerHeight,
      popupWidth: popupBox.width, fieldWidth: field.width, screenWidth: document.documentElement.clientWidth,
      rows: rows.length, whole: rows.filter(inside).length, active: focused.every(inside),
    };
  }, frameBox);
}

/** The room that a chip's list promises, as `expectRoomKept` asks of a dropdown: on the screen, off its chip, its first rows whole and the row in focus whole. A chip is narrower than its list, so the width is not asked. */
export async function expectPickListRoomKept(trigger: Locator, popup: Locator, label: string, promised = 4): Promise<DropdownShown> {
  const shown = await pickListShown(trigger, popup);
  expect(shown.popupTop, `${label}: the list stays on the screen`).toBeGreaterThanOrEqual(-1);
  expect(shown.popupBottom, `${label}: the list stays on the screen`).toBeLessThanOrEqual(shown.screen + 1);
  expect(shown.popupBottom <= shown.fieldTop + 1 || shown.popupTop >= shown.fieldBottom - 1, `${label}: the list does not cover its chip`).toBe(true);
  expect(shown.popupWidth, `${label}: the list fits the screen`).toBeLessThanOrEqual(shown.screenWidth + 1);
  expect(shown.whole, `${label}: the rows it promises are whole`).toBeGreaterThanOrEqual(Math.min(promised, shown.rows));
  expect(shown.active, `${label}: the row in focus is whole`).toBe(true);
  return shown;
}
