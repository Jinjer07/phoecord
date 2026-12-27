# The network plugins on an iPhone (5.5.2)

An interim result of 27.12.2026: the tests go on. `phoecord dev phone` of #1497 (debug build) on a Mac, an iPhone with iOS 18.1.1, Discord's **old client**. A second account in a browser sent and read the messages. Phoenix was not tried.

There are 40 network plugins to try, by [`../../PLUGINS.md`](../../PLUGINS.md) without TrustMeBro (not built) and CustomRPC (archived), and MessageLogger, which draws on the desktop but works over the network alone.

| | Count |
|:--|--:|
| Seen working | 22 |
| Seen not working | 2 |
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

## Seen not working

- **ImageLink**: a message that is only a link to a picture shows the picture without the link. The embed had the type and address the plugin looks for. With a word beside it the link is visible, but the old client may show that by itself. A guess, not proved: this client hides a lone link without comparing the addresses, and the plugin only changes the embed's address.
- **FavoriteEmojiFirst**: a favourite emoji (`:cat2:`) is not among the first suggestions of `:cat`, also after a restart of Discord. The raised scores reached the phone before that (log), so this client seems to order the suggestions by something else.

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
