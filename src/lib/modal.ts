// Keeps keyboard focus inside a modal sheet: if the focused control goes away
// (disabled, removed) focus returns to the sheet, so Escape and shortcuts keep
// working without reaching the views underneath.
export function modalFocus(node: HTMLElement) {
  node.tabIndex = -1;
  const refocus = () => {
    if (node.isConnected && !node.contains(document.activeElement)) node.focus({ preventScroll: true });
  };
  const onOut = () => setTimeout(refocus, 0);
  node.addEventListener("focusout", onOut);
  // Keep tracking after a control in the sheet is disabled while focused.
  const timer = setInterval(() => {
    if (document.activeElement === document.body) refocus();
  }, 250);
  setTimeout(refocus, 0);
  return () => {
    node.removeEventListener("focusout", onOut);
    clearInterval(timer);
  };
}
