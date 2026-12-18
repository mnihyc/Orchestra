/** Mounted once in the frame, so leaving Help or changing the screen does not lose the active step. The player's code (the guide's texts
 * and the settings registry they read) is fetched when a walk begins, not with the frame. */
import { Suspense } from 'react';
import { useEffect } from 'react';
import { useStore } from 'zustand';

import { client } from '@/api/client';
import { lazyPart } from '@/features/files/lazy';
import { useTutorialRun } from '@/features/help/tutorialState';
import { tutorialOf, type TutorialDefinition } from '@/help/tutorials';

const ActiveTutorial = lazyPart<{ tutorial: TutorialDefinition }>(() => import('@/features/help/ActiveTutorial').then((module) => ({ default: module.ActiveTutorial })));

export function TutorialHost() {
  const run = useTutorialRun();
  const userId = useStore(client.session, (state) => state.userId);
  useEffect(() => {
    if (run.id !== null && run.owner !== userId) useTutorialRun.setState({ id: null, opener: null });
  }, [run.id, run.owner, userId]);
  const tutorial = run.id === null ? undefined : tutorialOf(run.id);
  return tutorial === undefined || userId !== run.owner ? null : <Suspense fallback={null}><ActiveTutorial key={tutorial.id} tutorial={tutorial} /></Suspense>;
}
