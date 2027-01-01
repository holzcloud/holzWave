<!--
  SPDX-FileCopyrightText: 2026 holzcloud.ch
  SPDX-License-Identifier: GPL-3.0-only
-->
# Security notes

What holzWave does with what a program, or a far host, writes into a pane. Each point below is held by tests. How to report
a problem is in the [security policy](../SECURITY.md).

## What program output cannot do

- **The window title is never reported back.** A program can set a title; no query returns it into the input.
- **The clipboard is not reachable.** A program can neither read nor write it, and a clipboard query gets no text back.
- **Replies and events are capped.** The answers to a program's queries and the events a pane reports have fixed bounds,
  and so does the input that waits for an SSH server that does not take it.
- **Pictures are bounded** per pane and for the whole app ([configuration](config.md)).
- **Titles and names lose characters that hide or reorder text,** such as direction overrides and zero-width characters.
  Emoji sequences and right-to-left scripts stay as they are.

## SSH

- **Only current algorithms are offered.** No signature with SHA-1 (`ssh-rsa`), no compression. A server older than
  OpenSSH 7.2, or a device that only signs with SHA-1, cannot be reached.
- **A server opens no channel of its own** except the one for the socket `wsh` asked for. Agent forwarding is never
  offered.

## What a holzWave server cannot do to the app

An app shows what a server sends like the output of any other program, and takes nothing else from it:

- Nothing goes back to the server because of what it sends: no answer to a query, no clipboard text.
- A picture that names a file or shared memory of this computer is refused, and nothing is opened.
- The session's directory and environment are the server's: no local pane starts there, and a path printed in such a pane
  is not shown in this computer's file manager.
- A title loses characters that hide or reorder text, and errors and notices are the app's own sentences.
- Unread output is bounded at 24 MiB per pane and at 96 MiB over all panes of the server, plus about 1 MiB for each
  attached pane (at most 16), so that a pane that reads is not stopped by those that do not. A snapshot is bounded at
  16 MiB, and a message that never ends does not stop the app from leaving.
- The device token goes only to the address it was issued for, over a certificate the operating system trusts.

## Fixed on main after 0.0.2

These are fixed in the source and are not in a release yet. 0.0.2 and earlier do not have the fixes.

- A refused clipboard request wrote text of the program's own choosing back into the input.
- Server: a signed-in device could make the server hold synced files in memory without bound.
- Server: a web window that reconnected by itself kept its session alive past the idle time.
- Server chart: in the `acme` mode the first certificate could never be issued, and a `LoadBalancer` or `NodePort` Service
  could hide the address of each client from the limits per address.
- Server: anyone who reaches the port could make it hold unfinished request bodies without bound, until memory ran out.
- Server: sign-in, unlock and device code limits could be passed by sending many attempts at the same moment.
- Server: anyone could fill the data volume with audit lines of failed passkey and single sign-on requests.
- Server: anyone could fill the data volume with audit lines of failed password sign-ins for names that do not exist.
- Server: a change in a session made with a password could be confirmed with the password alone, without the authenticator's code.
- Server chart: a person's program that filled `/tmp` got the whole pod evicted, and the Compose file gave `/tmp` no size.
- Server: a half-finished password sign-in survived a change of the password.
- Server: a device named with blanks made the device lists unreadable, so no device could be revoked there.
- Server: a new recovery code on screen could be thrown away by another button, and a failed replacement removed the old one.
- Server: an upload still under way when its account was deleted or disabled, or its device revoked, was stored.
- Server: an administrator could end the only account able to sign in as one, if another had been invited and never enrolled.
- Server: a person's own programs could steer their worker so that the memory of the server grew without bound.
- Server: a sign-in that gave up while a worker was starting could lock that person out until the server restarted.
- Server: a program detached from a pane kept running after its account was disabled or deleted, if no worker ran.
- Server: a program could escape the kill that ends a person's processes, by ending its main thread or by forking on and on.
- Server: a changed password, a replaced authenticator and a removed passkey left the person's other sessions signed in.
- Server: a change could be confirmed through single sign-on without a new sign-in at the provider, however old the one there was.
- Server: an invitation that was still open could not be withdrawn.
- Server: nothing said that devices stay signed in after `Sign out everywhere` and come back when a disabled account is enabled.
- A link of a previewed Markdown file opened in the browser build without a question, whatever its text said, and a link
  whose address named a user opened without one in a pane.
- A history hit showed a command without marking the characters in it that hide or reorder text.
- A search that stopped at the engine's bound showed the number of matches it held as the total.
- A PDF of any length was taken into the memory of the window.
- `wsh view` and `wsh edit` from a pane out of focus, also from a host, moved the keyboard into the preview they opened.
- Panes that printed nothing kept their pictures when the store of all panes was full, so other panes could store none.
- One read of compressed small pictures could take that store several MiB past its bound.
- A sync server that served an older list of connections, integrations or secrets had it applied.
- A Cloudflare gateway profile kept its provider key when it was pointed at another service behind the gateway.
- A path printed in a pane of a server session, an SSH or another connection was shown in this computer's file manager
  after a click, so the other side chose what appeared.
- A holzWave server could stop the app from signing out or detaching by never finishing a message.
- A holzWave server could fill 384 MiB of unread output over sixteen panes.
- A sign-in kept while the server was being asked could have its token sent to the earlier server and then be forgotten.
- A damaged record of which pane shows which session was replaced without a copy.
- A server set to more than 64 sessions per person showed as unreachable in the app.
- A flood of small pictures filled a pane's picture store for good.
- The pictures of all panes together had no bound.
- Titles and names kept characters that hide or reorder text.
- A search in a large history could use up the memory of the app.
- Unstyled text in equal default colours was not reported as hidden.
- A resize during a search in a large history could freeze a pane.
- A synced file with the highest version count a file can carry made the count of the next write wrap around to zero.
- A damaged record of the last sync run was written anew without a copy.
- With a proxy named in the environment, a plain `http` request to a sync target or a server on this computer went to
  the proxy, with the password or the token. It now goes to this computer only.
- The copies the sync keeps in `sync-conflicts/`, the connection list among them, could be read by other users of the
  computer where the data folder is open to them. New copies are readable by their owner only.
- A synced file that did not load (another version, damaged) replaced a good one without a copy.
- Synced secrets with one value too long for the keychain were applied in part. Such a set is now refused as a whole.
- A downloaded file of more than 4 MiB, the size a synced file may have, was still put in place. It is now refused.
- A WebDAV server could send version tags of any length, which grew the record of the sync past the size it is read
  at, and no run worked from then on.
- A sync target that went back to an older version of a file replaced the newer one here without a copy. The newer one
  is now kept in `sync-conflicts/`.
- A sync target could ask a computer to use 1 GiB of memory to derive the key, before the passphrase was checked and
  at every run. The limit is now 256 MiB.
- A `settings.json` from another computer set the program that new panes start and the kinds of link a click opens on
  this one. Both now stay on each computer.
- A sync account file that was changed outside the sync form could send the app password to another server.
- A connection list that was changed outside the connection form could send a saved password or passphrase to
  another host.
- The connection list and the list of which pane runs which connection could be read by other users of the computer
  where the data folder is open to them.
- The record of where each saved password belongs was written anew when it could not be read for a moment, so
  every other saved password was asked for again.
- A save of a connection that kept its secret and could not write the file could delete the secret.
- A damaged file of which pane runs which connection was dropped and written anew without a copy.
- A connection list file over its size limit was not kept, and the next saved connection wrote over all of them.
- A connection list file could carry characters that hide or reorder text in a host or a user name, so the question
  about a new host key could read as another host. Such a connection is now refused.
- A connection list file with more than 256 connections was not checked for jump hosts that lead back to
  themselves, and connecting through such a loop ended the app.
- A key path that named a pipe or an endless file could hang a login or use up the memory of the app.
- A server that took no input, or left the request for a channel unanswered, could keep an SSH pane from closing,
  and so could another login of the same connection after it was lost.
- A `wsh` request from a pane was still answered after its connection had been moved behind another jump host.
- A login question could be titled with a host other than the one the answer went to, when the connection was
  changed while it logged in. Such a question is not shown.
- Input typed while an SSH connection was down could reach the new shell cut, without a word, and so could input that
  had queued up for the old shell.
- The sizes named by a holzWave server queued without bound and could bypass the pacing of frames.
- Titles from a program reached the window without a pace.
- A slow reader of a pane's output could hold many times its bound.
- A pane with a failed thread did not end.
- Debug output of a pane's settings included the values of environment variables.
- A size report was sent late; a directory name with non-ASCII letters was read wrongly on macOS; a held pane accepted a
  paste cue.
- Input for an SSH server that takes none waited without bound.
- Some Markdown sources made the preview use up memory or run for a very long time.
- A very long directory listing from an SFTP server was read into memory as a whole.
- The copied form of a document exceeded its limits at the deepest level.
- The paste preview left some invisible characters unmarked, and a held key could answer its question.
- A PDF page could ask for a very large bitmap, and a failed load kept its worker.
- A run of text in a row could claim more cells than the row has.
- File names with hidden characters were shown, and saved by a download, without a sign of them.
- Saving a file over SFTP could write through a link and did not keep the temporary file private; saving a local private
  file widened its mode for a moment; opening a named pipe as a file held a thread.
- The build used a Node.js version behind a security release.
- An SSH server could open channels nobody had asked for, an agent channel among them, until the memory of the app
  was used up. Each one is now refused.
- SSH logins still offered RSA signatures with SHA-1 and compression before the login. Both are gone: a server
  that can do nothing else is refused.
- holzWave's own known hosts file was read with no bound on its size or kind, and a host written in another case
  met a changed key as a first contact. It is now read like the person's own.
- The file browser showed the message of an SFTP server's error as the server wrote it, of any length and with
  characters that reorder text. It is now cleaned and cut.
- A widget file could hold a command or a link with characters that hide or reorder text, so what was pasted on the
  prompt could read as something else. Such a widget is now left out.
- Long note widgets could make the notes file larger than the app read, and a notes file that did not load was written
  over at the next save. Both kept nothing of the notes; the file is now read at its full size or kept as `.bad`.
- A `settings.json` with very many unknown keys, from a hand or from the sync, kept the start busy for minutes.
- A command removed from the history stayed readable in the journal beside `history.db` for some time.
- Where the home folder was open to other users of the computer, they could read the notes, the layout, the working
  directories and the settings. The data folder is now closed to them, at the next start for one that exists.
- The `.bad` copy of a damaged file was written through a link or a pipe found at its name.
- Every file of `widgets/` was read at each opening of the sidebar, however many there were.
- A layout file edited by hand could give two windows the same label.
- A layout file of another version was taken as it was and written back without what this build does not know.
- A settings, session or layout file that could not be read was replaced by the next save.
- A `settings.json` from the sync could turn "Local only" off, or let terminal text go to a model on this computer
  without being asked, on a computer that had it set otherwise. These settings now stay on each computer.
- An AI provider address whose host name ends in a dot was looked up a second time, past the check of the address,
  so it could be reached where "Local only" or the rule for plain `http` forbids it.
- An AI provider that sent back part of its key, cut or split, got that part into the error text.
- A chat over a gateway or a local server in the Anthropic dialect stopped working with the newest models after terminal
  context had been sent: every later request carried reasoning of a history that had since changed, and was refused.
- After an AI provider's address was changed, the stored reasoning of earlier answers, with its signatures and
  encrypted parts, was sent to the new address.
- An AI provider that sent the key back as the code of an error inside an answer got it into the error text.
- A tool call from a reply that Ollama or a compatible server had cut short, at the output limit or by a filter, was
  still offered for approval.
- The agent's file tools refused a write to `.git/hooks` and `.git/config` but not to the other places that make git run
  a program: the directories of a submodule or work tree below `.git`, a `.git` file, and `~/.config/git/config`.
- The agent's file tools could write a file that the system starts at login and read several files that hold a token
  (GitHub CLI, cargo, the password store, the macOS keychains). Each call still asked for approval.
- A command of the AI assistant that could not run did not mark the turn, although its reason can be the words of the
  server: an approval asked before it stayed valid.
- Some invisible characters reached an AI provider, and a key split by one of them was not redacted.
- A pane title could write a context marker into the line that stands for earlier terminal context in a chat.
- After the connection of a running pane was removed or pointed at another host, or one of its jump hosts was, the
  assistant's file and command tools acted on this computer, or on another host, while the pane still showed the old one.
  After a jump host was edited, `wsh` requests and the install of `wsh` were still accepted for such a pane.
- An approval card showed some characters that draw nothing, variation selectors among them, as nothing, so a command
  could carry text the person did not see.
- `Insert at prompt` offered a line of a reply that held characters that draw nothing, such as variation selectors.
- A pane stayed shared with the AI chat when the provider's interface or the path of its address was changed, although
  a gateway path picks the account and the service behind it.
- With "keep terminal context in saved chats" on, the output of earlier tool calls of a chat went to a provider, model or
  address the chat was switched to later.
- A model that runs in Ollama's cloud, behind an address on this computer, counted as this computer: "Local only" let
  it through and `auto` shared a pane with it without asking.
- Ending the share of a pane with the AI chat failed, and the pane stayed shared, while the chat's destination could not
  be used, for example right after "Local only" was switched on.
- A program in a pane could void the context you were about to send to the AI chat by asking with `wsh ai` again and
  again.
- Switching "keep terminal context in saved chats" off left the text in the temporary files of interrupted writes.
- When the app was closed while it removed kept terminal context from the saved chats, the rest stayed in the files.
- A new AI provider could be saved, and a model named, with characters that hide or reorder text in the name or in
  the address. What was saved before is kept as it is.
- The text of a message in the AI chat was drawn with direction overrides and invisible characters, so it could read
  in another order than it holds. Names, titles and labels there now keep the joiners of emoji and joiner scripts.
- `Share pane` of the AI chat also acted on a press that a script of the page made.
- The preview of terminal context kept saying how the text would be saved after "keep terminal context in saved chats"
  had been changed. The change now ends the preview.
- Sharing the preview of a file on another computer with the AI chat followed a link, also into a place that holds
  secrets.
- A `settings.json` that could not be used, or a wrong value of `ai_local_only` in it, switched "Local only" off. It now
  stays on until the file or the settings say otherwise.
- An approval card of an integration did not hold the profile's variables, its isolation or the path of the program, so
  a change of them after the card was shown still ran.
- A synced integration profile could set variables that switch the check of a TLS certificate off, choose an
  interpreter or load code.
- A tool in a folder below one that anyone can write was used, such folders stayed in the `PATH` a tool got, and a tool
  ran in the app's working folder.
- On Windows the check of the arguments of a batch file missed a name that ends in dots or spaces, and a `%` in its
  path was let through.
- A tool that printed a secret it was given got it into the fault, the note or the view.
- A card of a Kubernetes or Talos action from a pane that had chosen no context named no cluster, had no production
  mark and passed no context, while the tool acted on its current one.
- A row name that had been cleaned, cut or numbered for display could select another object.
- A held `Enter` on a production card made both presses.
- The server accepted a display name or a passkey name that holds characters that hide or reorder text. Such a name is
  now refused; one that was stored before is kept as it is.
- AI: the approval card did not show plainly where a path that is a link or relative really leads; the target could stand
  out of sight in a box that scrolls.
- AI: a protected folder was compared by name, so another name of it (`/System/Volumes/Data/...` or `/.vol/...` on macOS, a
  bind mount on Linux) was not refused.
- AI: the file tools did not refuse the credentials of Talos, GAM and Vault (`~/.talos`, `~/.gam`, `~/.config/gam`,
  `~/.vault-token`).
- AI: switching kept terminal context off left the `.bad` copies of damaged chats, which can hold that text.
  The copies are deleted at the moment the setting is switched off. Whoever switched it off with an earlier version
  switches it on and off once to delete the old ones.
- A Kubernetes, Talos, Azure or GAM7 block in a pane that chose no context did not say which one it read, so a production
  one had no mark.
- Windows: the Azure CLI was started through `az.cmd`, so the command interpreter read its arguments. Not yet run on Windows.
- Windows: holzWave did not check who can change a tool, so another account of the computer could exchange one. Not yet run
  on Windows.
- Every pane held the same token of the local `wsh` socket and named its own pane, so a program in one pane could act for
  another.
- Windows: a program of the same account that connected to the `wsh` pipe and sent nothing kept its place, and eight of them
  stopped `wsh`. Not yet run on Windows.
- A program or a host could fill a tab with previews through `wsh view` and `wsh edit`, and one asked from the pane in focus
  took the keyboard.
- The question before a paste started on the button that pastes, so one press of `Enter` too many answered it.
- Text from an input method went to the program without the question of a paste when it held control characters.
- A login question that came after a connection was lost took the keyboard, so what was being typed for a pane could go
  into its field.
- A link to a host name with letters that look like those of another opened without a question.
- A link in an AI reply opened without a question when its text named another address.
- A program that showed picture after picture could keep a pane busy for minutes. Such a pane now drops its pictures after
  about half a second of slow work, however small the pieces are that the program writes, and also when it writes short text
  between them. It is not closed, so a program that goes on is slowed down and its pictures are dropped again. A program that
  follows each slow picture with at least as much time of quick output, or of silence in pauses of a second or more, keeps
  them. Measured on a Mac only: 30 000 pictures of one pixel took 11 s before and take 2 s now.
- The lines a pane keeps for scrolling back had no bound in bytes, so rows packed with combining marks could use up memory.
- A title, or a pane name set by a program, made only of characters that show nothing left a tab or a pane without a name.
- A save in the editor through a symbolic link put a plain file in the place of the link. Such a save is now refused.
- A save or a paste over the server's limit closed the connection of the browser build without saying why.
- Windows: a key path on a network share made Windows sign in to that computer, whoever had written the path. Not yet
  tried on Windows.
- A sync server that served an old list of connections beside the newest secrets could have a password sent to an
  earlier host. Every computer needs the new version; an older one refuses the new form of the synced secrets.
- A saved password or passphrase that the system keychain did not remove with its connection stayed there without a word.
