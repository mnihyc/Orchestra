/** The player of one walk: a spotlight on the real screen and a panel beside it. */
import { useRouter } from '@tanstack/react-router';
import { useEffect } from 'react';
import { createPortal } from 'react-dom';
import { useTranslation } from 'react-i18next';

import { useDismissed } from '@/features/help/Dismissed';
import { ArticleGuideLink } from '@/features/help/ArticleGuideLink';
import { useHelpState } from '@/features/help/state';
import { leaveTutorial, useTutorialRun } from '@/features/help/tutorialState';
import { TARGETS } from '@/help/targets';
import { useLocalizedGuide } from '@/help/localized';
import { type TutorialDefinition } from '@/help/tutorials';
import { boundedStep, nextStep } from '@/help/tutorials/progress';
import { TutorialExample } from '@/features/help/TutorialExample';
import { TutorialPlaces } from '@/features/help/TutorialPlaces';
import { Button } from '@/ui/Button';
import { Spotlight, useSpotlightTarget } from '@/ui/Spotlight';

export function ActiveTutorial({ tutorial }: { tutorial: TutorialDefinition }) {
  const { t } = useTranslation();
  const router = useRouter();
  const guide = useLocalizedGuide();
  const dismissed = useDismissed();
  const run = useTutorialRun();
  const index = boundedStep(run.step, tutorial.steps.length);
  const step = tutorial.steps[index];
  const target = useSpotlightTarget(step === undefined ? null : TARGETS[step.target].selector);
  const shownArticle = useHelpState((state) => state.article);
  useEffect(() => { target?.element.scrollIntoView({ block: 'nearest' }); }, [target?.element]);
  useEffect(() => {
    const element = target?.element;
    if (element === undefined || step?.advanceOn !== 'click') return;
    const clicked = (event: MouseEvent) => {
      if (!(event.target instanceof Node) || !element.contains(event.target)) return;
      const outcome = nextStep(index, tutorial.steps.length, true);
      if (outcome === 'finished') { dismissed.finish(tutorial.id); leaveTutorial(); }
      else { dismissed.keepStep(tutorial.id, outcome); useTutorialRun.setState({ step: outcome }); }
    };
    // Observe the person's act before it opens a modal and hides its originating control.
    document.addEventListener('click', clicked, true);
    return () => document.removeEventListener('click', clicked, true);
  }, [target?.element, step?.advanceOn, index, tutorial, dismissed]);
  if (step === undefined) return null;
  const illustrated = target === null && step.example !== undefined;
  const ready = target !== null || illustrated;
  const move = (to: number) => { dismissed.keepStep(tutorial.id, to); useTutorialRun.setState({ step: to }); };
  const next = () => {
    const outcome = nextStep(index, tutorial.steps.length, ready);
    if (outcome === 'finished') { dismissed.finish(tutorial.id); leaveTutorial(); }
    else move(outcome);
  };
  const screen = step.screen ?? run.origin;
  const dialog = target?.element.closest('[role="dialog"]') ?? null;
  const dock = dialog === null ? run.dock : null;
  const ownGuide = router.state.location.pathname.replace(/\/$/, '') === `/help/${tutorial.article}`
    || dock !== null && shownArticle === tutorial.article;
  const guideTitle = guide?.articles.find((one) => one.id === tutorial.article)?.title;
  const atTop = target !== null && target.rect.top + target.rect.height > window.innerHeight / 2;
  const panel = <section role="region" aria-label={t('helpRelease.player.title')} data-testid="tutorial-player"
    className={`${dock !== null ? 'relative max-h-[60dvh] shrink-0 overflow-y-auto' : dialog === null ? `fixed inset-x-3 ${atTop ? 'top-3' : 'bottom-3'} z-50 sm:left-auto sm:w-96 max-h-[80dvh] overflow-y-auto` : 'relative z-50 mt-3'} flex flex-col gap-3 rounded-lg border border-border-strong bg-surface p-4 shadow-lg`}>
    <header className="flex flex-wrap items-center justify-between gap-2"><h2 className="text-base font-semibold">{t(tutorial.title)}</h2><span className="text-xs text-text-muted" role="status">{t('helpRelease.player.step', { step: index + 1, total: tutorial.steps.length })}</span></header>
    <p className="text-sm text-text" aria-live="polite">{t(step.text)}</p>
    {illustrated && step.example !== undefined && <TutorialExample kind={step.example} />}
    {step.destination !== undefined && <TutorialPlaces destination={step.destination} />}
    {target === null && !illustrated && <p className="text-sm text-text-muted" role="status">{t('helpRelease.player.missing')}</p>}
    <div className="flex flex-wrap items-center gap-2">
      <Button size="sm" disabled={index === 0} onClick={() => move(index - 1)}>{t('helpRelease.player.back')}</Button>
      <Button size="sm" variant="primary" disabled={!ready} onClick={next}>{t(index + 1 === tutorial.steps.length ? 'helpRelease.player.finish' : illustrated ? 'helpScreenReview.continueExample' : 'helpRelease.player.next')}</Button>
      <Button size="sm" variant="ghost" onClick={() => { dismissed.keepStep(tutorial.id, index); leaveTutorial(); }}>{t('helpRelease.player.leave')}</Button>
      {target === null && screen !== null && <Button size="sm" onClick={() => router.history.push(screen)}>{t('helpRelease.player.open')}</Button>}
      {!ownGuide && guideTitle !== undefined && <ArticleGuideLink article={tutorial.article} title={guideTitle} />}
    </div>
  </section>;
  return <><Spotlight target={target} />{createPortal(panel, dock ?? dialog ?? document.body)}</>;
}
