/** The reads-again of a wait that has no query of its own to hang them on: `read` is called while `waiting` is true, as often as `readAgainAfter` says. */
import { useEffect, useRef } from 'react';

import { readAgainAfter } from '@/api/readAgain';

export function useReadAgain(waiting: boolean, read: () => void, whileUpMs?: number): void {
  const latest = useRef(read);
  useEffect(() => { latest.current = read; });
  useEffect(() => {
    if (!waiting) return;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const next = () => { timer = setTimeout(() => { latest.current(); next(); }, readAgainAfter(whileUpMs)); };
    next();
    return () => clearTimeout(timer);
  }, [waiting, whileUpMs]);
}

/** `read` is called once when the live connection comes back after it was up while the page was shown; the first connection is no return, and its subscription catches up by itself. */
export function useReadWhenBack(connected: boolean, shown: boolean, read: () => void): void {
  const was = useRef(connected);
  const beenUp = useRef(false);
  useEffect(() => {
    if (connected && !was.current && beenUp.current && shown) read();
    was.current = connected;
    if (connected) beenUp.current = true;
  }, [connected, shown, read]);
}
