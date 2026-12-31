# Architecture

## Crates

- `airlock-cdp`: launches Chromium and speaks the DevTools protocol over inherited
  anonymous pipes. There is no debugging TCP port, because any local process could
  use one to read every session.
- `airlock-core`: sessions, snapshots, actions, egress guard, tools, MCP server.
- `airlock-agent`: the agent in the app. It does the user's tasks with the models of AI
  providers.
- `airlock-vault`: encrypted store for accounts, AI providers, conversations and history.
- `airlock-cli`: the `airlock` binary.
- `airlock-app`: the desktop app (Tauri, React). It hosts the engine that all agents
  share, and is the only place where questions are answered.

## A session

Each session is an in-memory browser context with its own cookie jar, storage and
egress proxy. Nothing it stores is written to disk except downloads. A small pool of
contexts is prepared ahead of time, so opening one is instant.

**Several agents in one session.** A session does one call at a time, and its steps go
to the active tab. Agents that share a session would type into each other's pages that
way, so `act` and `observe` can name a `tab`. The call then works there, and the active
tab stays the same for calls that name none. A popup belongs to the call whose step
opened it, and that call ends rather than going on in a tab it did not name. What a page
in another tab does meanwhile, such as opening a window or a dialog, is not taken for
the doing of the step, and is told to whoever works in that tab. A ref of another tab is
refused with the name of the tab it is from.

An approval is for the tab the step is in as well, together with the page that opened it
and the windows it has opened, since those work with one another. A call does not wait
for what the user is asked about other tabs, and neither does another question. When a
tab is closed, nothing waits for the answers it needed, and what happened in it is told
in the one that opened it. Tabs that show pages of the same origin can use one shared
worker, and nothing tells for which of them it does something: it is taken to work for
the running call if that is in such a tab, and otherwise for the one that started it. A
service worker belongs to no tab, so every call waits for it, but what was allowed for a
step covers it only if the step is in a page of its origin. The user sees the tab that
was worked in last, or the one in which they were asked to do something. When they give
the page back, a running call goes on in its own tab, whichever they have looked at. Only
a call that has asked them for something and names no tab goes on where they are, as that
may be what it asked for.

## Reading a page

`inject.js` runs in an isolated world of every frame. It walks the DOM once and emits
lines of text with interactive elements inline: `[kqx12 button "Save"]`. The letters
identify the document and are never reused within a session, the number identifies the
element. A ref can therefore never be applied to a different page than the one it came
from. The letters come in random order, so a page cannot guess one to forge an element
in its text. Hidden, off-screen and
visually-hidden content is left out. Password and card values never leave the browser;
they are masked in screenshots too.

Everything a page controls is returned inside a `<page untrusted="true" id="…">` block
whose id is random per reply. Text outside the block is Airlock's own.

**Choosing by name.** `click` takes the name of an element instead of its ref, for what an
earlier step of the same call brings up. `select` works on dropdowns that a page builds
itself as well as on native ones: it opens the list with a click, finds the option and
clicks that. Each of these clicks is judged by itself: what the user allows for one, be it
opening the list or the first of several values, does not cover the next. Names have to
match as a whole, apart from case. If several things have the name, nothing is chosen: the
answer lists them, and `nth` says which one is meant. So a list is read to its end, also
one that loads or draws its options only when scrolled, for up to 20 seconds; if that is
not enough, the agent is told so. Its end is believed only when no request is open and
nothing has come for 300 ms after a move, which is why a list that was read whole is
remembered for as long as the document lives. A list counts as that of a control when the
control names it or when it appeared after the click, never because it happens to be open.
A control that names a list of its own is never given the options of another, even while
its own is empty. What the page says about a failure is freed of secrets before it is
shortened, since half a secret could not be recognized any more.
Afterwards the control has to show the option. If nothing about it has changed, the step
fails, and with it the rest of the call. When a click names something that was there
before the call, and an earlier step may bring another of that name, it waits 700 ms for
that and otherwise says which one it took. Lists without ARIA roles are not recognized;
there the option can be clicked by name.

After each action the core waits for the page to settle and returns a line diff against
what the agent last saw. Only requests that the action started, directly or as a short
chain, are waited for: pages poll and stream all the time. When navigation and requests
are done, the page is done once nothing has happened in it for 100 ms and a frame has
been drawn since the last change, since what a frame changes may go on with the next
one, and frames can be far apart. Those 100 ms are watched every time. A shortcut would
save half of them, but whatever says sooner that a page has nothing to do, such as an
idle callback, does not know of databases, workers and other work outside of the page's
thread, and an answer that comes too early breaks a whole workflow. They are watched in
small steps. One that ends late shows that the page or the computer was busy, or that
timers are slow, so it counts only in part and more steps have to follow: on a slow
computer the wait gets longer by itself. A database that is only being made is not in
the list of databases yet, but holds up the answer. So the page is not done before two
quick answers in a row, and slow ones make the wait longer. So does a step of more than
50 ms, since what such work asked for may take as long again. Those are signs, not proof:
on an overloaded computer a write that takes much longer than they did can be missed.
A page that never comes to rest, such as one with a ticker, is returned after about a
second, and up to two later if the browser is so slow to answer about databases that it
must be writing. Frames of other sites are asked too, each in its own process. Workers count as
part of the page that started them, shared ones too: what they load is waited for, and
so is what they compute, since a worker answers only when its thread is free. A click is
checked at every frame level, so an overlay in a parent page cannot swallow or redirect
it. A page that stops answering is reported within seconds, and the next `navigate`
replaces its tab.

Nothing tells beforehand whether the answer to a request will change the text. So requests
to other sites are waited for like the page's own, up to three seconds after the document
is parsed, also when they turn out to be statistics; known trackers never get out at all.

JSON fetched by the page is captured and can be read directly with `mode=network`.

## Egress guard

Every context is forced through its own loopback proxy, including loopback traffic,
workers, WebSockets and beacons. The proxy tunnels TLS untouched. It refuses private
and loopback addresses, resolves names itself and connects to the address it checked,
which rules out DNS rebinding. Trackers are dropped there too, unless the agent goes to
that site itself.

## Accounts

`airlock-vault` stores each account as one sealed file (XChaCha20-Poly1305, fresh nonce
per write, vault id and file name authenticated). The key is random and kept in the vault
itself, sealed with a second key that lives in the operating system's credential store, so
that the outer protection can change without rewriting every account. Account names and
sites are sealed too. The state from before the last session that changed an account is
kept as well; `airlock account undo` goes back to it.

The user signs in through the app or `airlock account add`, in a visible browser window no agent is
connected to. An agent then opens a session by account name. It never handles a password,
cookie or token.
Until the user saves or closes the window, the new state is only in memory: cancelling
keeps the login that was there.

An account never gets a Chrome profile directory. Its state (cookies, localStorage,
sessionStorage, IndexedDB) is imported into a fresh in-memory context and exported again
while in use and on close, so Chrome never writes a login to disk. Storage is moved
through an empty document that Airlock serves for the origin: no request is made and none
of the site's code runs.

A passphrase is optional. The outer key is then derived from it and the credential store's
key together (Argon2id), so neither is enough alone. Setting, changing or
removing it replaces the key in the credential store, so an old copy of the vault cannot be
opened with the new one. The app asks for it once after each
start; locking closes the open accounts and forgets the key.

- **One user at a time.** A lock file held by the process prevents two sessions from
  rotating the same tokens.
- **Pinned to its sites.** Every top-level document request, redirects and popups
  included, must go to one of the account's sites. Embedded frames and subresources are
  the site's own business, wherever they lead: payment and bank checks depend on that.
  Only state belonging to those sites is stored: signing in through another provider does
  not store that provider's login, unless it is added with `--site`.
- **Signing in is the user's part.** An agent cannot type into password fields of a
  signed-in session. It could otherwise replace the stored login with somebody else's and
  have the user's data saved there.
- **Scrubbed output.** The account's credentials, including a stored password and what the
  site issued a moment ago, are matched against everything returned to the agent and masked in screenshots, so
  a page that prints its own session token does not leak it. This happens before a page is
  searched or cut to size, so an agent cannot find a token out piece by piece. Names, values and
  addresses are cut in the page, which does not know what is secret: there, what follows a cut goes
  along as far as it takes to recognize a credential, and is removed once the credentials are
  hidden. What the user is shown and what the history keeps is cut the same way. A page that deliberately
  re-encodes a token gets past this, but it could as well send it to its own server.
- **A lost cookie jar is not saved.** When Chrome's network process dies, a new one starts
  empty. A marker cookie tells that apart from a sign-out, and the stored login is put
  back.

Not carried over: non-extractable WebCrypto keys (WhatsApp Web, device-bound sessions),
service workers, caches, and storage partitioned under another site. Object stores that
do not fit into 8 MB per origin, or hold more than 5000 records, keep the last copy that
did. Someone who can write the vault's files can put an older copy of an account back.

### Copies

A session opened with `read_only` works on a copy of the account's state as it is at that
moment, also while another session has the account. Any number of copies can be open, which
is how an agent reads many pages at once. A copy inherits nothing else: no approvals, no
open tabs. It is held to the `read-only` mode below whatever the account's own mode is, and
its state is never saved.

A copy shares the login with the original. A site that hands out a new token with every use
and then refuses the old one may end the login when a copy uses it.

### Signing in again

The user can store a name, a password and an authenticator key for an account. They are
sealed in a file of their own. When a page the agent opens turns out to be the sign-in page,
Airlock goes to the address the user stored, signs in there, and goes on to where the agent
wanted to go. The agent can also ask for that with the action `sign_in`. It learns whether
it worked.

- **Never on a page the agent chose.** A form that is open already is not filled in, however
  much it looks like a sign-in. It could be one that creates an access token or turns off
  the second factor.
- The password goes only into a password field, in the top document, on exactly the origin the
  user named, over https, in a form that is sent to one of the account's sites. Every button
  of the form has to do so too, and none may send it to another window or frame. The script
  that checks this is the one that fills it in, so nothing can change in between.
- If the button of the form there says that it does something else, such as adding a key,
  the user is asked.
- While the login is being entered, a request to any other site that contains it is stopped.
- A login that the site refused is not tried again until the user stores it again, and there are
  at most five sign-ins an hour, so that no account gets locked.
- A page that wants the password or a code alone, as sites do before something serious, is a
  question to the user.
- Requests of that tab that belong to signing in are not asked about, except payments,
  deletions, messages and giving access. An account that agents may only read is still
  signed in again, since the login is the user's own.
- The sites of an account cannot be changed so that the stored login's address is left out.
- The password and the key are masked in everything the agent sees from the start of the
  session, and appear in no log. If the agent writes the password by itself, masking it
  would confirm the guess. It is shown as the agent wrote it then, and the history says so.
- What was refused is remembered until Airlock ends, so a client that starts
  `airlock mcp --standalone` again and again tries a wrong password each time.

It works for forms with a name, a password and a code, on one page or several. Passkeys,
codes by message and captchas are left to the user (`ask_user`).

## Sensitive steps

Airlock looks at a step twice, because each look has a blind spot:

- **Before the click.** What an element is called, what its form asks for and where it
  leads: "Delete", "Place order", card fields. Pressing Enter in a form counts as its
  default button. This works in many languages and on every site, but a button can be
  called anything.
- **At the request.** In sessions with an account, every document, fetch, XHR and beacon
  request that changes data is held in the browser before it leaves (`Fetch` domain,
  workers included) and judged by method, address, GraphQL operations and the fields that
  name an operation in the query or the body (JSON, form or multipart). A "Continue"
  button that places an order is caught here. This also applies to requests the page makes
  long after the agent's last step.

A sensitive step waits for the user. The question goes to the app with the element, the
form's content, the text around it and a picture.

**What an answer covers.** This element, in this document, with this text and these
fields around it, and requests *of the same kind* while the step runs, or one such request
in the same tab within a minute. If the button says "Send" and the page also deletes
something, that is a second question. A request that is asked about by itself is allowed
once, for this address and body; an identical one asks again. "All of this kind" covers
one kind on one host until the session ends; payments, security settings, access and files
are asked about every time. After the answer the page is
looked at again, and if anything of the above changed, nothing is done.

**While waiting.** A tool call waits 45 seconds, since clients give up after a minute. The
question stays, and the agent repeats the step to pick up the answer. Requests and page
dialogs are held up to five minutes, so nothing runs twice. If nobody can be asked, or
too many questions are open, the answer is no.

Each account has a mode:

| Mode | Asks about | Refuses |
| --- | --- | --- |
| `sensitive` (default) | sensitive steps and requests | |
| `every-change` | also every changing request to the account's sites while the agent acts and for a minute after; pages save things by themselves all the time, so later ones only when sensitive | |
| `read-only` | | every changing request, whoever starts it, except ones known to only look something up |

Sessions without an account ask only about uploads, and about payments on a page with card
fields or a payment provider's frame, because there is little of the user's to damage.
Everything else goes straight through there, also deleting, sending and a "Place order"
button without card fields. The agent is told so, and to ask the user itself before
anything hard to undo.

Files are copied before the user is asked, so what was approved is what is uploaded, and
the same file with other contents is a new question. Airlock's own data cannot be
uploaded.

**What it cannot do.** The judgement is a set of rules, not understanding, and a help
against mistakes and injected instructions, not a wall against a site that wants to
deceive. It misses:

- a sensitive step whose button and request both look harmless;
- operations named in a language or an encoding the rules do not know, such as persisted
  GraphQL queries sent by hash, or binary bodies;
- data sent over a WebSocket or WebRTC, which the browser does not let us hold. There only
  the look at the element applies, in every mode.

For accounts where that matters, use a stricter mode, or do that part yourself.

## History

Each session of an agent has a record: every step, what the agent was told or shown, every
question with its picture and its answer, every changing request to the account's sites and
why it was let through or stopped, when the user took over, and when a stored login was
used. What the user does themselves is not in it. Steps name elements as the agent saw
them, since refs mean nothing later. The app plays a record back step by step. It does not
repeat anything.

A thread per session writes it, so no step waits for the disk. Secrets are masked before
anything is written. Text typed into fields that look like they take one is left out, and
so is text that looks like a token or went into an element the agent was never shown.

**Tampering shows.** Records are sealed with a key that is derived from the vault's, so the
passphrase protects them too. Each is bound to its session, its number and the hash of the
record before it. When a session ends, a sealed index notes how many there are and the last
hash; the index has a sealed end marker of its own, and the account list says that there has
to be one. So changing, removing, swapping or cutting off records shows, and so does deleting
a session or everything. Damage to the index stays noted after it is written on. After a
crash the last records of a session may be missing, which is indistinguishable from somebody
removing them; it is shown as not properly closed.

The hash of the last line of the index is also kept in the system's credential store, so
putting all files back to an earlier copy shows as well. Restoring a backup yourself does
too; deleting the history in the app settles it.

It is no proof against somebody who can use the vault's key: such a program can write a
false record. While a vault with a passphrase is locked, new sessions without an account leave no record; those
that were open before go on being recorded.

**Looking for something.** The app's history page asks for a digest of every record: its
sites, what was asked and answered, what was stopped or failed, and whether it is unchanged.
A search decrypts the records again and looks through all of their text. Both work through a
few records at a time, and nothing of it is written to disk: there is no index, digests stay
in the window's memory, and they are gone when it closes or the accounts are locked. The
account list guesses from the last session's digest that a login has expired, unless a newer
one was saved since.

**Copies outside.** The user can save one session as text. The window only names the
session; the app writes the text and asks for the place with the system's dialog, after
the window has said that the file is not encrypted. Neither agents nor pages can cause it. In
the file, what came from pages is indented behind a mark, so that it cannot pass for
an entry of its own.

If the record cannot be written, because the disk is full or far too slow, agents go on.
The record ends there and says that it is not complete.

## Tasks in the app

The user can write a task in the app instead of using an agent of their own. `airlock-agent`
then asks a model of an AI provider what to do, does it, and tells it what came of it, until
the task is finished or needs the user.

**No way round anything.** All that this agent has of the browser is `Toolbox`, the same as an
agent from outside. So the egress guard, the questions, the limits of an account, the hiding of
credentials and the history apply to it as well, without a line of code that would have to
remember them. It has less, in fact: Airlock opens the session itself, with the account, the
limit and the start page the user has chosen, and the model has no tool to open another. A task
can be held to a stricter limit than its account, never to a looser one. Only files that the user
attached or the session downloaded can be uploaded. Besides `act` and `observe` the model can
give the task a name and finish it.

**Who is speaking.** The user's words are messages of the user. Airlock's own go into the same
messages as `<airlock>` notes, and that mark is taken out of everything else. What pages say is
only ever in the result of a tool, in the block with the random id. A page can still try to talk
a model into something, which is why questions do not depend on the model.

**Messages.** What the user writes while the agent works is delivered after the current step.
During a question it counts as *Don't allow* for that step, which the window says before, and the
model gets the refusal and then the message. When the user steers, it goes along when they give
the page back. Pausing holds the next step on the page. The agent still
answers what the user writes meanwhile.

**When a provider fails.** An answer counts only once it is there as a whole, so a connection
that breaks off never leads to half a step. Limits, overload and lost connections are tried
again, with growing pauses. A refused key, missing credit or a missing model stop the task at
once, and so does a provider that goes on failing. The page stays open and nothing is lost: the
user can try again, or go on with another model. Airlock never changes the provider or the model
by itself, since the pages would go to somebody else. After 250 answers without a word from the
user the task stops and asks whether to go on. A conversation that gets too long is summed up by
the model; the user still sees all of it.

**What leaves the computer.** The task, the messages, the text of the pages the agent reads, the
screenshots it asks for and the names of attached files go to the provider the user has chosen,
and to nobody else. The window says so beside the button that starts a task. Credentials are
hidden before, as for every agent. OpenAI and Google are asked not to store the conversation;
what a provider really keeps is up to its terms.

**API keys** are sealed in the vault, each in a file of its own together with the address it was
entered for. A key is never sent to another address, redirects are not followed, and plain http
is accepted only within the user's own network. After it is saved, the window gets no more than its
last four letters. Neither the model nor an agent from outside gets it. If a provider repeats a
key in an error, it is taken out before anybody reads it.

**Conversations** are kept in the vault, sealed like the rest, for as long as the history, and not
at all if the history is turned off. That is how a task can be continued later: the browser is
opened again at the last page, and the model is told that it was closed. What the user and the
agent wrote is also in the record of the session, without stored logins. While a vault with a
passphrase is locked, neither the keys nor the conversations can be read, so no task can run.

The protocols are Anthropic's Messages, OpenAI's Responses, Google's Interactions, and Chat
Completions for servers that are compatible with it. The prices in `price.rs` are a fixed list,
so costs in the app are estimates, and there are none for models that are not in it.

## The app and its agents

`airlock mcp` passes messages between its client and the app, over a named pipe (a Unix
socket elsewhere) with a random name and a token that stand in a file in the user's data
directory. The channel carries the agent tools only. An agent cannot answer a question,
unlock the vault or change a setting through it, and sees only sessions it opened itself.
They are closed when it disconnects. When the app closes or applies new settings,
`airlock mcp` answers what was open with an error, and finds or starts the app again for
the next call.

The windows load only the app's own files, fonts included, under a content security policy
without inline scripts or network access. The main one and the one for questions draw their own
title bar. A third, small one says when a task is done and can do nothing but open it. Each may call only the commands it needs
(`capabilities/`). Text from pages and agents is shown as text, set apart from Airlock's
own words, without characters that reorder or hide it. It stands behind "glass", with round
corners and the name of who said it, while Airlock's own words are flat with straight corners. The
headline of a question says only what Airlock knows itself; an amount or a name from the page is shown
as the page's. In the history, the marks that say
what the user answered or Airlock stopped come from the record's own kinds of entry, never from
text, and a step with a name Airlock does not know is shown as unknown. The buttons of a question stay off
for a moment after it appears, and none is focused, so neither `Enter` nor `Esc` answers it.

Watching a session streams the live page. Taking over passes the user's mouse and keyboard
to that same page, so nothing is moved or reloaded, and agent steps are refused meanwhile;
one that is running stops at its next click or key. Pictures load while the user steers.
Allowing a step gives the page back.
The account stays pinned to its sites, and what the user does themselves is not
questioned. Closing the window gives the page back.

## Languages

The app is in English and Arabic. In `ui/src` the English text is the key: `t("Open")` looks
it up in `lang/ar.ts`, and a text without a translation does not compile. `rich` does the same
for a text with elements in it, and `count` picks the form of a noun that a number asks for,
since Arabic has more than two. Values are put in with marks that keep their direction apart
from the text around them, after `plain` has taken out whatever marks they had.

Everything outside of the windows speaks English, because agents hear most of it too: errors,
reasons and the steps in a record. `appSays` translates those with the patterns in
`lang/says.ts`, and `lang/steps.ts` does it for steps. A text that no pattern fits is shown as
it is. A test looks up each pattern in the source, so that a changed message does not lose
its translation unnoticed. `lang.rs` has what the system shows: the tray, titles and dialogs.

The stylesheet has no left and right, only start and end, except for pages, addresses and
code. A model hears about the language of the app in its first note, if that is not English,
and still answers in the one the user writes in.

## Updates

The app asks GitHub for newer releases and, on Windows, installs one when the user says so. An
installer is accepted only with a signature by the release key, made for
exactly the version that was announced, and only if that is newer than the running one. So
neither a changed file nor an old version under a new number is installed. Agents can neither
see nor start an update. See [releasing.md](releasing.md).

## Threat model

Trusted: the Airlock process, the browser binary, the user's OS account.
Untrusted: every web page, and the agent, which may be acting on injected instructions.

Not defended against: anything already running as the same user, which can ask the
credential store for the key just as Airlock does unless there is a passphrase, or press
the app's buttons (this includes an agent that has a shell or controls the desktop), browser zero-days, and a site attacking its own users.

Airlock keeps credentials from the agent, not content. What an agent reads in one session
it can repeat in another; only the credentials themselves are out of its reach.

A system-wide HTTP proxy setting is not honoured; traffic goes out directly.
