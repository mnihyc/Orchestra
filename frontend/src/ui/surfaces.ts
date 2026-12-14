/** What a tooltip or a hint stands in front of: a list, a menu or a dialog that is open. Such a surface, not the hint, takes the Escape key. */
export const surfaceOpen = (doc: Document = document): boolean => Array.from(doc.querySelectorAll<HTMLElement>('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]'))
  .some((element) => element.closest('[data-tooltip-content], [hidden], [inert]') === null && (doc.defaultView ?? window).getComputedStyle(element).display !== 'none');

/** Whether an inspection card is drawn: it lies between a hint and the surfaces below it, so the hint's Escape is the card's top layer's and the card keeps its own for the next. */
export const inspectionOpen = (doc: Document = document): boolean => Array.from(doc.querySelectorAll<HTMLElement>('[data-inspection-card]'))
  .some((element) => element.closest('[hidden], [inert]') === null && (doc.defaultView ?? window).getComputedStyle(element).display !== 'none');
