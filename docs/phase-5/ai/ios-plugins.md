# The network plugins on an iPhone (5.5.2)

An interim result of 29.12.2026: the tests go on. `phoecord dev phone` of #1497 (debug build) on a Mac, an iPhone with iOS 18.1.1, Discord's **old client**. A second account in a browser sent and read the messages. Phoenix was not tried.

There are 40 network plugins to try, by [`../../PLUGINS.md`](../../PLUGINS.md) without TrustMeBro (not built) and CustomRPC (archived), and MessageLogger, which draws on the desktop but works over the network alone.

| | Count |
|:--|--:|
| Seen working | 37 |
| Seen not working | 0 |
| Partly seen, open | 0 |
| Not seen yet | 1 |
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
| NewGuildSettings | a server joined from the phone is muted at once, with @everyone and role mentions off |
| OverrideForumDefaults | with `defaultLayout = 2` and `defaultSortOrder = 1` a forum's menu shows gallery and date posted as chosen, and the newer post comes before an older one with a later reply |
| StickerPaste | a picked server sticker is held, with a note from PhoeCord; the second account sees nothing until the next text goes out, then both in one message. The free account cannot pick a sticker in a DM, so this needs a server's own sticker |
| VoiceRejoin | Discord closed in a voice channel and opened 25 s later: back in it, still muted. The channel was empty, so `preventReconnectIfCallEnded = "none"` was set; without it the plugin saw that nobody was there and stayed out |
| KeywordNotify | a message with the word, from a muted server, raises the notification (log). Desktop notifications were switched off for the run, so the notification itself was not seen |
| ValidUser | a mention shown as "unknown-user" in the browser gets a placeholder with the id, since Discord refused the lookup (403). Another one, which Discord answered, shows the name |
| NoProfileThemes | a profile's theme colours are gone after a restart of Discord. A profile effect stays |
| FakeProfileThemes | a bio with a hidden `[#ff0000,#0000ff]` turns the profile red to blue. The old client on the iPhone drew the hidden characters as a row of boxes behind the bio's text; they are taken out there since, seen the same day. Your own bio still shows them |
| NoBlockedMessages | a live message of a blocked account leaves no trace; with the plugin off the "1 blocked message" line comes. With `filter_history` the older ones are gone too after a restart of Discord |
| RelationshipNotifier | unfriended by the second account: the notification goes out at once (log). Blocking and unblocking from the phone raises none. Desktop notifications were switched off for the run |
| FixImagesQuality | with `originalImagesInChat = true` a 3000×2000 PNG in the chat comes from `cdn.discordapp.com`, all 4,133,179 bytes of the uploaded file; without it the phone connects to `media.discordapp.net`. Seen with a test build that also let the picture hosts through PhoeCord. Without the option the plugin does nothing on a phone |
| ValidReply | opening a chat: "Message could not be loaded" over a reply becomes the message. Discord sent the message itself each time, so a test build took `referenced_message` and the original out of the page. A reply that arrives while its chat is open is not mended, see below |
| OnePingPerDM | Discord open on another channel, three messages in a row in a DM that was read: the banner comes for the first one only, the next two are marked silent (log) and show none. With the plugin off each of two messages brings its banner. In the old client these banners made no sound here, with the plugin off either, though the iPhone's and Discord's notification settings allow it; the phone's own silent switch was not checked. The push that comes while Discord is closed is Discord's, the plugin does not reach it |

## Made to work

- **ImageLink**: the old client hides the link of a message that is one link and nothing else, and has one simple embed. It does not compare the addresses (read in Discord's web client, which shares its code), so a changed embed address did nothing. An invisible character behind the link now keeps it. Seen on 27.12.2026: a lone link to a picture shows the link and the picture. A word added by editing: a second account, without PhoeCord, got the text without the character, but with two spaces. The second space is fixed since, by unit tests only.

- **FavoriteEmojiFirst**: the old client throws the saved scores away and works them out from the recent uses (read in the web client), so on an iPhone each favourite gets ten made-up uses. Seen on 27.12.2026: the favourite `:cat2:` comes first for `:cat`. They are taken out when the client saves through PhoeCord. When it saves without PhoeCord they do stay in the account, seen on 28.12.2026:
  1. Discord loaded its emoji settings through PhoeCord (nothing made-up came from the account), then the phone's proxy was switched off with Discord still running. 👀 was sent and Discord put in the background.
  2. Proxy on, Discord started again: `GET /users/@me/settings-proto/2` brought the made-up uses back. PhoeCord took them out of the answer (its log says so).
  3. 💯 sent through PhoeCord: Discord saved with `PATCH`. After another start the same `GET` brought none.

  So the leak is real, and one save through PhoeCord with the plugin on cleans it up. Whoever stops using PhoeCord right after it keeps them in the account.

## Known limit

- **ValidReply, a reply arriving in an open chat**: the plugin lets it through, looks the message up and sends it in a `MESSAGE_UPDATE`. The client keeps "Message could not be loaded": it takes `referenced_message` from a new message or a loaded page, not from an update (seen on the iPhone, and read in Discord's web client, which shares its code). Opening the chat again should mend it, since the plugin knows the message by then; that was not tried. Only our test build made this happen: in every reply we saw, Discord had sent the message. Asking before the reply goes on would hold up the gateway, which plugins must not do. The same update is what Android gets for a loaded page (5.4.2), so it should fail there too; not tried.

## Not seen yet

- MusicRichPresence: needs a Last.fm account.

## All together

28.12.2026, about 14 minutes on the same iPhone: the 37 above and `commands` switched on at once (debug build, log at debug level). A direct chat, a test server with a forum and a voice channel, and one server of 285,000 members, with scrolling, search, a profile, commands, a sticker, two full restarts of Discord, 45 s and 3 min in the background.

- Discord did not crash and every chat opened loaded. PhoeCord's log has no warning, no error and no stopped plugin.
- Seen at work in this run: ClearURLs, FixEmbeds, SendTimestamps, TextReplace, WriteUppercase, DeArrow, BlockKeywords, ImageLink, MessageLogger, OnePingPerDM (log), ValidUser, VoiceRejoin, FriendInvites, StickerPaste, ShowHiddenChannels, FavoriteEmojiFirst (log), NoTrack (log). The others were on, but nothing in the run called for them or it was not looked at.
- A link put in by a TextReplace rule went out with its `utm_source` and as `x.com`: ClearURLs and FixEmbeds did not act on it. Sent again as ordinary text it was cleaned. Fixed since: TextReplace runs before both now (unit test only, not seen again on the iPhone).
- PhoeCord's process stayed between 44 and 52 MB. The longest waits a plugin caused: 700 ms on opening a chat (ValidUser asking Discord for two users), 254 ms on `view-friend-invites`, 137 ms on opening a chat (DeArrow asking for titles).
- The log has 21 debug lines "invalid HTTP method parsed", mostly three at a time: something on the phone sends the proxy what is not HTTP. Nothing visible went wrong with it; what sends it was not looked into.

## Cannot be tried here

- iLoveSpam: needs an account Discord marks as a spammer.
- GameActivityToggle: a phone reports no games.
- SpotifyShareCommands: the test account has no Spotify connected.
