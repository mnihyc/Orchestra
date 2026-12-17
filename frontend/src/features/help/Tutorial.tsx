/** Short walks on the real screen. Only the person clicks, writes, grants or sends. */
import { useRouter } from '@tanstack/react-router';
import { GraduationCap } from 'lucide-react';
import { useTranslation } from 'react-i18next';
import { useStore } from 'zustand';

import { client } from '@/api/client';
import { useDismissed } from '@/features/help/Dismissed';
import { ArticleGuideLink } from '@/features/help/ArticleGuideLink';
import { useHelpState } from '@/features/help/state';
import { beginTutorial } from '@/features/help/tutorialState';
import { useLocalizedGuide } from '@/help/localized';
import { TUTORIALS } from '@/help/tutorials';
import { boundedStep } from '@/help/tutorials/progress';
import { Button } from '@/ui/Button';

/** A walk may be started from its article, from this screen or from the full list. */
export function TutorialList({ article }: { article?: string }) {
  const { t } = useTranslation();
  const router = useRouter();
  const guide = useLocalizedGuide();
  const dismissed = useDismissed();
  const origin = useHelpState((state) => state.origin);
  const userId = useStore(client.session, (state) => state.userId);
  const tutorials = article === undefined ? TUTORIALS : TUTORIALS.filter((one) => one.article === article);
  return <ul className="flex flex-col gap-3 p-3" data-testid="help-tutorials">{tutorials.map((tutorial) => {
    const finished = dismissed.isFinished(tutorial.id);
    const step = finished ? 0 : dismissed.stepOf(tutorial.id);
    const guideTitle = guide?.articles.find((one) => one.id === tutorial.article)?.title;
    return <li key={tutorial.id} className="flex flex-col gap-2 rounded-lg border border-border p-3">
      <h3 className="flex items-center gap-2 text-base font-medium"><GraduationCap aria-hidden />{t(tutorial.title)}</h3>
      <p className="text-sm text-text-muted">{t(tutorial.about)}</p>
      {tutorial.id === 'first-thread' && <TopicPicture />}
      {finished && <span className="text-xs text-text-muted">{t('helpRelease.player.finished')}</span>}
      <div className="flex flex-wrap gap-2"><Button size="sm" disabled={userId === null} onClick={(event) => {
        if (userId === null) return;
        const fromHelp = router.state.location.pathname.startsWith('/help');
        const from = fromHelp ? origin : router.state.location.pathname;
        beginTutorial(tutorial.id, step, userId, from, event.currentTarget);
        useHelpState.setState({ overlay: false });
        const screen = tutorial.steps[boundedStep(step, tutorial.steps.length)]?.screen;
        if (fromHelp && from !== null) router.history.push(from);
        else if (fromHelp && screen !== undefined) router.history.push(screen);
      }}>{t(finished ? 'helpRelease.player.again' : step > 0 ? 'helpRelease.player.resume' : 'helpRelease.player.start')}</Button>
      {article !== tutorial.article && guideTitle !== undefined && <ArticleGuideLink article={tutorial.article} title={guideTitle} />}</div>
    </li>;
  })}</ul>;
}

/** The first lesson shows the product's two conversations, as native interface elements. */
function TopicPicture() {
  const { t } = useTranslation();
  return <figure className="rounded-md bg-bg-subtle p-3 text-sm" aria-label={t('helpRelease.player.picture')}>
    <div className="grid grid-cols-2 gap-3"><div className="rounded-lg border border-border p-2"><span className="font-medium">{t('access.kinds.chat')}</span><p className="mt-1 text-text-muted">{t('helpRelease.player.picturePeople')}</p></div><div className="rounded-lg border border-border p-2"><span className="font-medium">{t('access.kinds.thread')}</span><p className="mt-1 text-text-muted">{t('helpRelease.player.pictureAgent')}</p></div></div>
    <figcaption className="mt-2 text-xs text-text-muted">{t('helpRelease.player.picture')}</figcaption>
  </figure>;
}
