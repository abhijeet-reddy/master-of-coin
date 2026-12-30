import { useEffect, useRef } from 'react';

/**
 * Ref for a message that scrolls into view when it appears, for one that answers a
 * button outside the scrolling area (#259). Give the element a `scroll-margin-block`
 * so it clears the edge.
 */
export function useReveal<T extends HTMLElement>(reveal: boolean) {
  const ref = useRef<T>(null);

  useEffect(() => {
    if (reveal) ref.current?.scrollIntoView({ block: 'nearest' });
  }, [reveal]);

  return ref;
}
