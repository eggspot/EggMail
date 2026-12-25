import type { Child } from 'eggmail-ui';
import type { Card, ContactEntry } from '../../api/types';
import { Avatar } from '../../components/Avatar';
import { Button, IconButton } from '../../components/Button';
import { CopyIcon } from '../../components/CopyButton';
import { Icon } from '../../components/Icon';
import type { IconName } from '../../components/Icon';
import { useFormats, useText } from '../../i18n';
import { dateOf } from '../../lib/eventText';
import { CALENDAR_PATH, SEARCH, mailPath } from '../../lib/places';

export interface ShownPerson {
  name: string;
  address: string | null;
  note?: string;
  card?: Card;
}

interface PersonDetailProps {
  person: ShownPerson;
  mailboxId: string;
  canWrite: boolean;
  onBack: () => void;
  onWrite: (address: string) => void;
  onEdit: (card: Card) => void;
  onDelete: (card: Card) => void;
}

interface Row {
  icon: IconName;
  label: string;
  value: Child;
  copied?: string;
}

const DAY = /^\d{4}-\d{2}-\d{2}$/;

function useRows() {
  const { contacts: words } = useText();
  const { dayName } = useFormats();
  const labelOf = (name: string, { kind }: ContactEntry) => {
    const known = kind && words.kinds[kind.toLowerCase()];
    return known ? `${name}, ${known}` : name;
  };
  const cardRows = (card: Card): Row[] => {
    const { emails, phones, addresses, birthday, url, note, nickname } = card;
    return [
      ...emails.map((entry): Row => ({ icon: 'mail', label: labelOf(words.email, entry), value: entry.value, copied: entry.value })),
      ...phones.map((entry): Row => ({ icon: 'phone', label: labelOf(words.phone, entry), value: <a href={`tel:${entry.value}`}>{entry.value}</a>, copied: entry.value })),
      ...addresses.map((entry): Row => ({ icon: 'pin', label: labelOf(words.address, entry), value: entry.value })),
      ...(nickname ? [{ icon: 'user', label: words.nickname, value: nickname } as Row] : []),
      ...(birthday ? [{ icon: 'calendar', label: words.birthday, value: DAY.test(birthday) ? dayName(dateOf(birthday)) : birthday } as Row] : []),
      ...(url ? [{ icon: 'globe', label: words.website, value: url, copied: url } as Row] : []),
      ...(note ? [{ icon: 'text', label: words.note, value: note } as Row] : []),
    ];
  };
  return ({ card, address }: ShownPerson): Row[] => {
    if (card) return cardRows(card);
    return address ? [{ icon: 'mail', label: words.email, value: address, copied: address }] : [];
  };
}

export function PersonDetail({ person, mailboxId, canWrite, onBack, onWrite, onEdit, onDelete }: PersonDetailProps) {
  const { contacts: words } = useText();
  const { name, address, card, note } = person;
  const rows = useRows()(person);
  const about = [card?.title, card?.organization, note].filter(Boolean).join(' · ');
  const search = address && mailPath(mailboxId, SEARCH, null, new URLSearchParams({ q: `from:${address}` }).toString());
  const row = ({ icon, label, value, copied }: Row) => (
    <div class="detail-row">
      <Icon name={icon} />
      <div>
        <dt>{label}</dt>
        <dd>{value}</dd>
      </div>
      <div class="detail-row-end">{copied && <CopyIcon text={copied} label={words.copy(copied)} />}</div>
    </div>
  );
  return (
    <>
      <div class="detail-bar">
        <IconButton class="only-phone" icon="back" label={words.back} onClick={onBack} />
        <div class="detail-bar-end">
          {card?.mayChange && (
            <>
              <IconButton icon="pencil" label={words.change(name)} onClick={() => onEdit(card)} />
              <IconButton icon="trash" label={words.delete} onClick={() => onDelete(card)} />
            </>
          )}
        </div>
      </div>
      <div class="detail-body">
        <div class="contact-hero">
          <Avatar person={{ name, address: address ?? name }} size="lg" />
          <div>
            <h2>{name}</h2>
            {about && <p>{about}</p>}
            {address && (
              <div class="hero-actions">
                {canWrite && (
                  <Button kind="primary" icon="pencil" aria-label={words.write(name)} onClick={() => onWrite(address)}>
                    {words.writeMail}
                  </Button>
                )}
                <a class="btn btn-secondary" href={`${CALENDAR_PATH}?${new URLSearchParams({ invite: address })}`}>
                  <Icon name="calendar" /> {words.invite}
                </a>
                <a class="btn btn-secondary" href={search || undefined}>
                  <Icon name="search" /> {words.theirMail}
                </a>
              </div>
            )}
          </div>
        </div>
        {rows.length > 0 && <dl class="card detail-rows">{rows.map(row)}</dl>}
        {card?.owner && <p class="hint">{card.mayChange ? words.ofSomebody(card.owner) : words.onlyRead(card.owner)}</p>}
      </div>
    </>
  );
}
