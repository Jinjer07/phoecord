# The network plugins on an iPhone (5.5.2)

An interim result of 27.12.2026: the tests go on. `phoecord dev phone` of #1497 (debug build) on a Mac, an iPhone with iOS 18.1.1, Discord's **old client**. A second account in a browser sent and read the messages. Phoenix was not tried.

There are 40 network plugins to try, by [`../../PLUGINS.md`](../../PLUGINS.md) without TrustMeBro (not built) and CustomRPC (archived), and MessageLogger, which draws on the desktop but works over the network alone.

| | Count |
|:--|--:|
| Seen working | 17 |
| Seen not working | 1 |
| Partly seen, open | 4 |
| Not tried yet | 17 |
| Cannot be tried here | 2 |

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
| DeArrow | the title of a YouTube embed replaced |
| BlockKeywords | a message with a blocked word is not on the screen |
| FixCodeblockGap | no empty line under a code block; not compared with the plugin off |
| BetterGifAltText | "GIF - happy cat dance" as the image's description |
| NoTrack | `/science` and crash reports answered by PhoeCord (log) |
| MessageLogger | an edited and then deleted message stays, with its earlier text and both marks |

## Seen not working

- **ImageLink**: a message that is only a link to a picture shows the picture without the link. The embed had the type and address the plugin looks for. With a word beside it the link is visible, but the old client may show that by itself. A guess, not proved: this client hides a lone link without comparing the addresses, and the plugin only changes the embed's address.

## Partly seen

| Plugin | Seen | Open |
|:--|:--|:--|
| FavoriteEmojiFirst | the raised scores reached the phone (log) | an emoji made a favourite while Discord ran was not among the first three suggestions; to repeat after a restart of Discord |
| CustomCommands | `/phoecord tags` is in the list of commands with its options. It needs the `commands` plugin on and a restart of Discord | its answer |
| ShowHiddenChannels | 155 channels added to `READY` (log) | the channel list on the screen |
| OnePingPerDM | later messages of a DM marked silent (log) | the sound |

## Not tried yet

BetterSearch, FakeProfileThemes, FixImagesQuality, FriendInvites, KeywordNotify, MusicRichPresence, NewGuildSettings, NoBlockedMessages, NoProfileThemes, OverrideForumDefaults, petpet, RelationshipNotifier, SpotifyShareCommands, StickerPaste, ValidReply, ValidUser, VoiceRejoin.

After them: all that work switched on together for a longer run.

## Cannot be tried here

- iLoveSpam: needs an account Discord marks as a spammer.
- GameActivityToggle: a phone reports no games.
