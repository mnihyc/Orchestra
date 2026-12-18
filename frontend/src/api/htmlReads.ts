/** One-shot replies started by this document, never credentials kept between documents or readers. */
export interface HtmlReadReceipt {
  response: Response;
  sentAt: number;
  receivedAt: number;
}

export interface HtmlReads {
  scriptsReady: Promise<void>;
  /** The page's stylesheets that a sign-in document adds by script have loaded (or failed to): the application draws after them. */
  readonly sheetsReady?: Promise<unknown>;
  /** The address is one of the screens that stand in no frame of the workbench: the first shell draws no picture of it. */
  readonly plain?: boolean;
  /** The edge supplied an anonymous metadata response with this sign-in document. */
  readonly hasLoginMeta?: boolean;
  /** The emitted application and styles; development uses the source module directly. */
  application?: { file: string; styles: readonly string[]; initializers: readonly string[] };
  /** The anonymous first shell has painted; feature scripts may now use the remaining connections. */
  painted: () => void;
  /** The addressed screen has committed, or navigation has replaced it. Release its background shell read. */
  contentShown?: () => void;
  afterThreadContent?: Promise<void>;
  /** Settles when the document's first content, of whatever page, is on the screen; absent after that. */
  afterFirstContent?: Promise<void>;
  /** The sidebar of a returning Home or inventory may follow the first page draw, or a change of destination. */
  afterNavigationContent?: Promise<void>;
  /** The address this document opened, by which its first reads are kept for the next document of it. */
  readonly openingAddress?: string;
  /** The shell's read asked with the session: `/me/bootstrap`, or at the application's own address `/me/landing` (with the
   * conversation this device was last in), which the first shell read of the application asks the same way. */
  readonly shellRead?: string;
  /** The first content is on the screen: what only accompanies it may start. */
  firstContent?: () => void;
  /** The opening's reads have all been asked: an answer nobody took is not lent to a later read. */
  openingDone?: () => void;
  take: (request: Request) => Promise<HtmlReadReceipt | null> | null;
  /** Retire the addressed page's read while the shared shell continues loading. */
  visit: (pathname: string) => void;
  cancel: () => void;
}

/** What the build says of the document's files (`build/first-wave.ts`), which stays after the document's reads are done. */
export interface StartupPlan {
  /** The emitted chunk of the frame's code: the initializers its facade runs, and the names its exports have there (`shell/frameCode.ts`). */
  frame?: { file: string; initializers: readonly string[]; exports: Readonly<Record<string, string>> };
}

export function startupPlan(): StartupPlan | undefined {
  return typeof window === 'undefined' ? undefined : (window as Window & { __orchStartupPlan?: StartupPlan }).__orchStartupPlan;
}

/** Only the application client takes this document's initial reads; independent clients have their own transports. */
export function pageHtmlReads(): HtmlReads | undefined {
  return typeof window === 'undefined' ? undefined : (window as Window & { __orchStartupReads?: HtmlReads }).__orchStartupReads;
}

/** What the document's start-up script lends the sign-in screen: the reader of a page opening's lines, and the landing this device would go to. */
export interface SignInOpening {
  /** Reads the lines of an opening answer (`POST /auth/session/open`'s format, which a sign-in that names reads answers in): the
   * session's line, then each read as it is ready, by its position. `first` is the path of the read at position 0. */
  lines: (asked: Promise<HtmlReadReceipt>, count: number, first: string) => { session: Promise<HtmlReadReceipt>; reads: Promise<HtmlReadReceipt | null>[] };
  /** The landing read of this device, and the person whose last place it names (`null` where the device kept none). */
  landing: () => { read: string; user: string | null };
}

export function signInOpening(): SignInOpening | undefined {
  return typeof window === 'undefined' ? undefined : (window as Window & { __orchSignIn?: SignInOpening }).__orchSignIn;
}

/** The sign-in screen is here (it has taken over the document's card): what signing in will need is fetched, behind the rest, when the browser is idle. */
export function signInReady(): void {
  if (typeof window !== 'undefined') (window as Window & { __orchSignInReady?: () => void }).__orchSignInReady?.();
}
