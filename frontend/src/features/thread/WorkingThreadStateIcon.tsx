/** The mark of a thread that has an open page: running while its background work goes on, as its head says. Where no page of the thread is open it is the plain mark. */
import { useTranslation } from 'react-i18next';
import { usePublishedBackgroundWorking, withBackgroundWork } from '@/features/thread/backgroundWorking';
import { ThreadStateIcon } from '@/ui/ThreadState';

export function WorkingThreadStateIcon({ threadId, display, label, className, glyphRef }: { threadId: string } & React.ComponentProps<typeof ThreadStateIcon>) {
  const { t } = useTranslation();
  const working = usePublishedBackgroundWorking(threadId);
  const shown = withBackgroundWork(display, working);
  return <ThreadStateIcon display={shown} label={working !== null && shown !== display ? t('thread.header.workingInBackground') : label} className={className} glyphRef={glyphRef} />;
}
