/** After a refused submit, move to the first field that needs attention. */
export function focusFirstInvalid(formId: string): void {
  requestAnimationFrame(() => {
    document
      .getElementById(formId)
      ?.querySelector<HTMLElement>('[aria-invalid="true"]:not([disabled])')
      ?.focus();
  });
}
