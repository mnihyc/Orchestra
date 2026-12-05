/** The feed of a person (`user`): what happens to them wherever they look, told as events (their standing in a chat, a draft saved on another device, an approval that was decided, a route that changed), and the rows of their Inbox with its counters.
 *
 * One for the whole world, and the only one that takes a subscription to `user`: a part that has something to tell somebody calls `tell`,
 * and every connection of that person that follows their feed hears it. The Inbox is kept by the notifications double, which tells this
 * feed how far the person's Inbox has got (`inbox`) and sends its rows to the connections that follow it (`listeners`).
 */
import type { Part, Person, Subscriber } from './world.ts';
import type { PersonalRevision } from '../../src/generated/api-types.ts';

/** One connection that follows a person's feed, and the number of the last row of the Inbox it was sent. */
export interface Listening {
  subscriber: Subscriber;
  id: number;
  username: string;
  person: Person;
  last: number;
}

/** What the feed asks of the Inbox when a connection joins: where it has got to, and the frame of what the connection missed after a number. */
export interface InboxView {
  seq: (username: string) => number;
  missed: (username: string, since: number) => Record<string, unknown>;
}

export class UserFeed implements Part {
  private listening: Listening[] = [];
  private changes = new Map<string, number>();
  private broadcasts = 0;
  /** The Inbox the feed carries the rows of: put there by the world once it has both. */
  inbox: InboxView | null = null;
  /** Capture native row baselines before an admitted connection can observe later writes. */
  onJoin?: (listener: Listening) => void;
  /** Told of every event of a person before their connections are: the world cuts the person's hierarchy again where the server does (realtime/sync.rs, `hierarchy_readers_changed`). */
  onTell?: (username: string, data: Record<string, unknown>) => void;

  /** A native shell cut is captured before projecting its fields, even with no live reader. */
  revision(username: string): PersonalRevision {
    return { personal: this.changes.get(username) ?? 0, inbox: this.inbox?.seq(username) ?? 0, meta: 0, authority: this.broadcasts };
  }

  /** An event for the person's own feed. */
  tell(username: string, data: Record<string, unknown>): void {
    this.changes.set(username, (this.changes.get(username) ?? 0) + 1);
    this.onTell?.(username, data);
    for (const feed of this.listening) {
      if (feed.username === username) feed.subscriber.send({ op: 'event', id: feed.id, feed: 'user', data });
    }
  }

  /** An event for every connection that follows a feed, or for those of some people. */
  tellAll(data: Record<string, unknown>, users?: readonly string[]): void {
    if (users === undefined) this.broadcasts += 1;
    else for (const username of new Set(users)) this.changes.set(username, (this.changes.get(username) ?? 0) + 1);
    for (const feed of this.listening) {
      if (users === undefined || users.includes(feed.username)) feed.subscriber.send({ op: 'event', id: feed.id, feed: 'user', data });
    }
  }

  /** The connections that follow the person's feed. */
  listeners(username: string): readonly Listening[] {
    return this.listening.filter((feed) => feed.username === username);
  }

  /** Retire this reader's old projection before a permission-filtered baseline is read again. */
  invalidate(username: string): void {
    const affected = this.listeners(username);
    this.listening = this.listening.filter((feed) => feed.username !== username);
    for (const feed of affected) feed.subscriber.send({ op: 'resync', id: feed.id, feed: 'user', reload: true });
  }

  frame(subscriber: Subscriber, person: Person | undefined, frame: Record<string, unknown>): boolean {
    const id = Number(frame.id);
    if (frame.op === 'sub' && frame.feed === 'user') {
      if (person === undefined) {
        subscriber.send({ op: 'error', id, code: 'forbidden', detail: 'user' });
        return true;
      }
      const username = person.me.username;
      const seq = this.inbox?.seq(username) ?? 0;
      const since = typeof frame.since === 'number' ? frame.since : null;
      // A number from after what the Inbox holds means it was put back: the reader loads it anew.
      const reload = since !== null && since > seq;
      const joined: Listening = { subscriber, id, username, person, last: reload ? seq : (since ?? seq) };
      this.onJoin?.(joined);
      this.listening.push(joined);
      subscriber.send({ op: 'subscribed', id, feed: 'user', seq, mode: reload ? 'reload' : 'delta', personal_revision: this.revision(username) });
      if (!reload && since !== null && since < seq && this.inbox !== null) {
        subscriber.send({ op: 'sync', id, feed: 'user', prev: since, seq, data: this.inbox.missed(username, since) });
        joined.last = seq;
      }
      return true;
    }
    if (frame.op === 'unsub') {
      const before = this.listening.length;
      this.listening = this.listening.filter((feed) => !(feed.subscriber === subscriber && feed.id === id));
      if (this.listening.length === before) return false;
      subscriber.send({ op: 'closed', id, feed: 'user', reason: 'unsubscribed' });
      return true;
    }
    return false;
  }

  gone(subscriber: Subscriber): void {
    this.listening = this.listening.filter((feed) => feed.subscriber !== subscriber);
  }
}
