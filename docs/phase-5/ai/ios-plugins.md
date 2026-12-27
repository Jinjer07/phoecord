# The network plugins on an iPhone (5.5.2)

An interim result of 28.12.2026: the tests go on. `phoecord dev phone` of #1497 (debug build) on a Mac, an iPhone with iOS 18.1.1, Discord's **old client**. A second account in a browser sent and read the messages. Phoenix was not tried.

There are 40 network plugins to try, by [`../../PLUGINS.md`](../../PLUGINS.md) without TrustMeBro (not built) and CustomRPC (archived), and MessageLogger, which draws on the desktop but works over the network alone.

| | Count |
|:--|--:|
| Seen working | 24 |
| Seen not working | 0 |
| Partly seen, open | 1 |
| Not tried yet | 13 |
| Cannot be tried here | 3 |

## Seen working

| Plugin | Seen |
|:--|:--|
| ClearURLs | `utm_source` gone from a sent link, `a=1` kept |
| TextReplace | a word of a rule replaced |
| WriteUppercase | each sentence starts with a capital |
| NormalizeMessageLinks | `canary.` gone from a message link |
| FixEmbeds | `x.com` sent as `fixupx.com` |
| SendTimestamps | `12:34` in backticks sent as a timestamp, with `utc_offset_minutes` set |
| GifNames | `:name:` sent as the GIF's link; the name was put in the store by hand, not with the command |
| Unindent | shared indentation gone from a code block |
| AnsiColors | an `ansi` block typed without ESC arrives in colour |
| AnonymiseFileNames | a photo arrives with a random name |
| NoReplyMention | with "@ ON" in the reply bar the reply went out without a ping |
| DeArrow | the title of a YouTube embed replaced in the chat; in search results it stays as it was |
| BlockKeywords | a message with a blocked word is not on the screen |
| FixCodeblockGap | no empty line under a code block; not compared with the plugin off |
| BetterGifAltText | "GIF - happy cat dance" as the image's description |
| NoTrack | `/science` and crash reports answered by PhoeCord (log) |
| MessageLogger | an edited and then deleted message stays, with its earlier text and both marks |
| CustomCommands | `/phoecord tags` with `action:list` answers, for this user only. It needs the `commands` plugin on and a restart of Discord |
| FriendInvites | `/phoecord view-friend-invites` answers that there are none; making and revoking one not tried |
| ShowHiddenChannels | "No Access" channels with a lock in the list; opening one shows its kind, category and date. After a restart of Discord |
| petpet | `/phoecord petpet` with a `user` posts the GIF; the first one took 3.7 s |
| BetterSearch | `embedType:video` in the search of a DM finds only the message with a video embed |

## Made to work

- **ImageLink**: the old client hides the link of a message that is one link and nothing else, and has one simple embed. It does not compare the addresses (read in Discord's web client, which shares its code), so a changed embed address did nothing. An invisible character behind the link now keeps it. Seen on 27.12.2026: a lone link to a picture shows the link and the picture. A word added by editing: a second account, without PhoeCord, got the text without the character, but with two spaces. The second space is fixed since, by unit tests only.

- **FavoriteEmojiFirst**: the old client throws the saved scores away and works them out from the recent uses (read in the web client), so on an iPhone each favourite gets ten made-up uses. Seen on 27.12.2026: the favourite `:cat2:` comes first for `:cat`. They are taken out when the client saves through PhoeCord. When it saves without PhoeCord they do stay in the account, seen on 28.12.2026:
  1. Discord loaded its emoji settings through PhoeCord (nothing made-up came from the account), then the phone's proxy was switched off with Discord still running. 👀 was sent and Discord put in the background.
  2. Proxy on, Discord started again: `GET /users/@me/settings-proto/2` brought the made-up uses back. PhoeCord took them out of the answer (its log says so).
  3. 💯 sent through PhoeCord: Discord saved with `PATCH`. After another start the same `GET` brought none.

  So the leak is real, and one save through PhoeCord with the plugin on cleans it up. Whoever stops using PhoeCord right after it keeps them in the account.

## Partly seen

| Plugin | Seen | Open |
|:--|:--|:--|
| OnePingPerDM | later messages of a DM marked silent (log) | the sound |

## Not tried yet

FakeProfileThemes, FixImagesQuality, KeywordNotify, MusicRichPresence, NewGuildSettings, NoBlockedMessages, NoProfileThemes, OverrideForumDefaults, RelationshipNotifier, StickerPaste, ValidReply, ValidUser, VoiceRejoin.

After them: all that work switched on together for a longer run.

## Cannot be tried here

- iLoveSpam: needs an account Discord marks as a spammer.
- GameActivityToggle: a phone reports no games.
- SpotifyShareCommands: the test account has no Spotify connected.
