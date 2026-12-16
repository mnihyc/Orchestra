/** A setting whose source is a thread opens that thread's exact existing setting editor: its code comes when such an address is opened. */
import { Suspense } from 'react';
import { lazyPart } from '@/features/files/lazy';
import { useViewLocation } from '@/features/workbench/pageContext';

const ThreadSource = lazyPart<{ id: string; setting: string }>(() => import('@/features/help/ThreadSource').then((module) => ({ default: module.ThreadSource })));

export function SettingSourceJumpHost() {
  const location = useViewLocation();
  const thread = /^\/thread\/([^/]+)\/?$/.exec(location.pathname)?.[1];
  const key = new URLSearchParams(location.searchStr).get('setting');
  return thread === undefined || key === null || key === '' ? null : <Suspense fallback={null}><ThreadSource key={`${thread}:${key}`} id={thread} setting={key} /></Suspense>;
}
