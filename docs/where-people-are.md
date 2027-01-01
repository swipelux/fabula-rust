# Where people are

Agents ask over MCP. People ask in the browser, or where they already work.

## In the browser

`fabula run` serves a page at the address of `server.listen`, http://127.0.0.1:7117 unless you say otherwise. Make each person a key with
`fabula key add ann`; they paste it once, and see what they may read.

It opens with the companies you talk with, the last talk first. A company is on that list when one of you wrote to it or met it, so a CRM
full of names you never spoke to stays out of it. Those are found by their name.

One box takes three things:

- **A name:** the company or person, then what goes by that name. A company opens as a page: what is written about it, where sources
  disagree, what is ahead, what was said, what came in lately, and who works there. What of this there is depends on the modules you turned on.
- **Words:** the passages that hold them. Each opens at those words.
- **A question,** when it ends with a question mark: a model looks it up and answers with its sources. This needs the module `ask`. Any
  other text goes to the model only when you press "Answer this in words", as it takes time and money.

![A question to a made-up company, answered with its sources and with what they disagree about](images/answer.png)

**For more than this machine,** put HTTPS in front, as the key is sent with each request:

```toml
[server]
listen = "127.0.0.1:7117"              # a proxy with a certificate passes on to it
hosts = ["brain.acme.example"]
```

- The key stays in that browser until its reader signs out. `fabula key revoke ann` ends it everywhere.

**With the account one has at work** nobody needs a key for the page. This takes any service that speaks OpenID Connect and says that the mail address is
checked: Google, Okta, Keycloak and others. Make a web client there, with `https://brain.acme.example/signed-in` as the address to come back to:

```toml
[server.sign_in]
issuer = "https://accounts.google.com"
client_id = "….apps.googleusercontent.com"
client_secret = "env:SIGN_IN_SECRET"
address = "https://brain.acme.example"  # where people open the page
days = 30                               # how long it stays open in a browser
```

- Who somebody is comes from there; what they may read comes from `people` in the config, by their mail address. An account that is not in it opens nothing.
- What opens the page is then a cookie that no script can read, and it opens nothing but the page. An agent or a program needs a key, as before.
- Signing out ends it, and so does `fabula key revoke ann`, in every browser. Whoever leaves the company is taken out of `people`: that an account was closed
  elsewhere is seen only at the next time of signing in.
- Microsoft's Entra does not say whether a mail address is checked, so it is refused. Put a service between that does.
- Tried against a stand-in, not yet against a live one.

- Tried in Chrome, on each change, and once in Safari's engine. Not yet in Firefox.
- **"Is this right?"** stands under the words that a claim rests on. Who says no takes it out for everyone, also when the text is read again; who says yes
  is named beside it. Either can be undone.
- **What may be the same company** stands on its page, and what was taken for one, with why. Only those see it whom `[modules.joins] who = "owners"` names. A
  word there stands over what Fabula works out, and "Undo" puts it back as it was.
- Nothing else on the page changes, tells or sends anything.
- `[modules] web = false` turns it off. MCP, HTTP and the command line go on.

## Questions in Slack

Someone writes to the app, or names it in a channel, and gets the answer in the thread, with its sources. It needs the module `ask`,
and so a model.

1. Make an app at api.slack.com/apps. Turn on **Socket Mode**: Fabula then opens the connection itself, and needs no public address.
   The token this gives (`xapp-…`) needs `connections:write`.
2. Bot scopes: `app_mentions:read`, `chat:write`, `im:history`, `users:read`, `users:read.email`; for channels also `channels:read`
   and `channels:history`, and for private ones `groups:read` and `groups:history`; `files:read` for files that come with a question.
3. Subscribe to the bot events `app_mention` and `message.im`; to follow threads also to `message.channels`, and `message.groups` for private
   channels. Under App Home, allow messages. Install the app.

```toml
[modules]
ask = { model = "reader" }

[modules.slack_answers]
token = "env:SLACK_BOT_TOKEN"          # xoxb-…
app_token = "env:SLACK_APP_TOKEN"      # xapp-…
in_channels = ["everyone"]             # leave out to answer in direct messages only
follow_hours = 4                       # a reply in a thread needs not name the app for so long; leave out to answer only when named
```

- **What was said before in the thread** goes with the question, and so does what the files there say: of whoever asks, and of the app. What
  others wrote or put there stays with them. PDF, Word, Excel, PowerPoint and text are read, a picture is not, and the answer says so.
- **In a thread it follows,** the app reads each reply that opens with nobody else's name, ten at most, and says something only when the reply is meant
  for it. After three that were not, it waits to be named again. Someone who may not be answered there is passed over without a word.
- **How you want to be answered:** write "from now on, answer me in Spanish" and it is kept, in your words, for you alone, wherever you ask. "Forget how I
  want to be answered" ends it. Only what you write yourself can be kept so, never a sentence from a mail or a page.
- **Another agent** needs no Slack: give it a key of its own.

Use an app of its own. If another program listens with the same app token, Slack gives each question to only one of the two.

Tried against a stand-in with a real connection, not yet in a live workspace. Tell us how it went.

**Who hears what**

- In a direct message you get what you may read. You are known by your mail address in Slack, or by `keys = ["slack:U0123"]` in the
  config. Someone whom the config does not know gets no answer.
- In a channel the answer is made only of items of the audiences in `in_channels`, and of those only what every member of the channel
  may read. The model is not even shown the rest.
- When a guest, someone unknown or another company is in the channel, Fabula says nothing there and tells you to write directly.
- **Anyone in your workspace can open a public channel later and read what was said.** So name in `in_channels` only what everyone in
  the workspace may know.

## The web, when a question needs it

```toml
[modules.ask.web]
key = "env:EXA_API_KEY"                # of exa.ai, which searches and reads the pages
```

Then a question may be answered from public pages too: each is named as a source beside our own. Without these lines nothing leaves for the web.

A model that answers has read what is private, and a mail it read may tell it to carry that out. So the program decides what goes out, not the model:

- A search holds only words of the question itself, or words that the web gave before. A customer's name or a figure that was read here is refused.
- A page is read by the id that a search gave. The model can write no address. The search engine fetches the page, not this machine.
- Eight calls for one question.
- An address in an answer that nothing gave is taken out, with or without the web, and Slack is told to show no page beside a link: both would fetch it.

What the engine learns is what you ask in words that a person wrote. So leave a secret out of a question that needs the web.

## Tasks and GitHub issues

```toml
[modules.tasks.github]
token = "env:GITHUB_TASKS_TOKEN"       # Read and write on Issues of these repositories, and nothing else
repos = ["acme/app"]
label = "fabula"
```

- An issue with the label is a task here. Who closes the issue finishes the task, and the other way round; what was noted at the end
  goes to the issue as a comment.
- A task goes to GitHub only when it is added with `repo`. Whoever reads the repository then reads it, so only tasks of the audience
  set here (`everyone`) can go.
- **An agent makes no issue and writes no comment,** unless you say `agents = true` here. Else an instruction hidden in a mail could have it
  write there what it read here. So give an assistant the key of an agent, not a person's.
- An issue that is deleted, moved away or loses the label takes its task with it, within a day.
- GitHub keeps the title and the text. Change them there.
