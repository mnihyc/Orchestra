/** What a tooltip or a hint stands in front of: a list, a menu or a dialog that is open. Such a surface, not the hint, takes the Escape key. */
export const surfaceOpen = (doc: Document = document): boolean => Array.from(doc.querySelectorAll<HTMLElement>('[role="dialog"], [role="alertdialog"], [role="menu"], [role="listbox"]'))
  .some((element) => element.closest('[data-tooltip-content], [hidden], [inert]') === null && (doc.defaultView ?? window).getComputedStyle(element).display !== 'none');
