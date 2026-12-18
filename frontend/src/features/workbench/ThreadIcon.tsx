/** Visible tab icons observe native metadata independently of their paused conversation readers. */
import { useEffect,useMemo, type ComponentProps } from 'react';
import { useQuery } from '@tanstack/react-query';
import { useStore } from 'zustand';
import { useRouterState } from '@tanstack/react-router';
import { useTranslation } from 'react-i18next';
import { ApiError,client } from '@/api/client';
import { nodeQuery } from '@/api/nodes';
import { usePlacePages } from '@/features/navigation/usePlacePages';
import { currentThreadDisplay } from '@/lib/threadDisplay';
import { socket } from '@/realtime/live';
import { useThreadOpeningPaint } from '@/shell/useThreadOpeningPaint';
import { useThreadPart } from '@/realtime/stores/thread';
import { useTreeNode } from '@/realtime/stores/tree';
import { ThreadStateIcon,useThreadStateLabel } from '@/ui/ThreadState';
import { WorkingThreadStateIcon } from '@/features/thread/WorkingThreadStateIcon';

type Props=ComponentProps<typeof ThreadStateIcon>&{threadId?:string|undefined;rootId?:string|null|undefined};

export function LiveThreadStateIcon({display,threadId,rootId,className,glyphRef}:Props) {
  const {t}=useTranslation();
  const signedIn=useStore(client.session,(state)=>state.status==='signed_in');
  const painted = useThreadOpeningPaint();
  const phase=useStore(socket.status,(state)=>state.phase);
  const bootstrap=useQuery({...nodeQuery(threadId??''),enabled:painted&&signedIn&&threadId!==undefined&&rootId===undefined,retry:false,gcTime:0});
  const root=rootId===null?undefined:bootstrap.isFetchedAfterMount?bootstrap.data?.org_id??rootId:rootId??bootstrap.data?.org_id;
  const roots=useMemo(()=>root===undefined?[]:[{id:root,name:''}],[root]);
  const selection=useMemo(()=>({path_to:threadId??''}),[threadId]);
  // The thread open on the page was read whole when it opened and its live feed keeps that row current: its state is that row's,
  // and the way to it in the tree is not read for the icon (the tree, where it is shown, reads it for its own reveal).
  const here=useRouterState({select:(state)=>state.location.pathname===`/thread/${threadId}`});
  const open=useQuery({...nodeQuery(threadId??''),enabled:false}).data;
  const live=here&&open?.kind==='thread'?open.display:undefined;
  const metadata=usePlacePages(roots,selection,painted&&signedIn&&root!==undefined&&threadId!==undefined&&live===undefined);
  const {refetch}=bootstrap;
  useEffect(()=>{
    if(signedIn&&rootId!==undefined&&metadata.error instanceof ApiError&&metadata.error.is('not_found'))void refetch();
  },[signedIn,rootId,metadata.error,refetch]);
  const page=metadata.pages[0],native=page?.result.data?.nodes.find((node)=>node.id===threadId)?.thread?.display;
  const row=useTreeNode(threadId);
  const held=useThreadPart(threadId??'',(view)=>view.closed===null?view.thread?.display:null);
  // A read that failed for the line keeps the last state it reported, said as such; only a refusal of the reader removes it.
  const refused=metadata.error instanceof ApiError&&(metadata.error.is('authz.denied')||metadata.error.is('not_found'));
  const observed=(native===undefined&&live===undefined)||refused?null:currentThreadDisplay(held??undefined,currentThreadDisplay(native??live,currentThreadDisplay(row?.thread?.display,display??undefined)))??null;
  const label=useThreadStateLabel(observed);
  const snapshot=observed!==null&&(live===undefined&&page?.live!=='current'||phase!=='ready'||metadata.error!==null);
  const said=snapshot?t('threadStates.lastReported',{state:label}):undefined;
  return threadId===undefined?<ThreadStateIcon display={observed} label={said} className={className} glyphRef={glyphRef}/>
    :<WorkingThreadStateIcon threadId={threadId} display={observed} label={said} className={className} glyphRef={glyphRef}/>;
}
