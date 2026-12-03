/**
 * The round button in the conversation's bottom right corner, above the composer, that goes to the end of the conversation, with the
 * count of rows that came below while the reader was elsewhere. The row it stands in is there all the time and holds the button only
 * while the reader is away from the end: it covers no word, and the conversation does not change its size under a reader who is on
 * their way (a key that scrolls smoothly is stopped by a view that is resized).
 */
import { ArrowDown } from 'lucide-react';
import { useTranslation } from 'react-i18next';

import { useFormatContext } from '@/lib/appearance';
import { formatNumber } from '@/lib/format';
import { IconButton } from '@/ui/IconButton';

export function FollowButton({ shown, away, onClick }: { shown: boolean; away: number; onClick: () => void }) {
  const { t } = useTranslation();
  const { locale } = useFormatContext();
  const name = away > 0 ? t('timeline.newBelow', { count: away }) : t('timeline.jump');
  return (
    <div className="flex h-(--control-md) shrink-0 justify-center px-4" data-follow-row>
      <div className="flex w-full max-w-(--reading-width) items-center justify-end">
        {shown && <span className="relative">
          <IconButton variant="secondary" label={name} icon={<ArrowDown aria-hidden />} className="rounded-full shadow-md" onClick={onClick} data-follow-button />
          {away > 0 && <span aria-hidden className="pointer-events-none absolute -top-1 -right-1 min-w-5 rounded-full bg-accent-solid px-1 text-center text-xs leading-5 text-text-on-accent">{formatNumber(away, locale)}</span>}
        </span>}
      </div>
    </div>
  );
}
