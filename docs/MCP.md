# AI apps: Claude and ChatGPT

An AI app on the shop computer can read the Rasidu data and make draft purchase orders. The apps are Claude Desktop, the ChatGPT desktop app, and other apps that support local MCP servers.

You can ask, for example:

- "What did my shop sell today, and how did customers pay?"
- "Which medicines expire in the next 60 days?"
- "Make a draft order for the items with low stock from this supplier."

## Before you start

**Caution:** The data that the AI app reads goes to the company that runs the app. This is Anthropic for Claude and OpenAI for ChatGPT.

- The access is off until an owner turns it on.
- The server works on this computer only. It opens no network port and has no internet address.
- It does not work in the web page or the phone app of Claude or ChatGPT.

## Turn on the access

1. Sign in to Rasidu as an owner.
2. Open **Settings > AI apps**.
3. Turn on **Let AI apps read the shop data**.
4. Read the message and click **Turn on**.

The AI apps see the store that is open at that time.

## Connect Claude

1. Install Claude Desktop and sign in with your Claude account.
2. In Rasidu, click **Connect Claude**.
3. Quit Claude Desktop completely. On Windows, also quit it from the icon near the clock.
4. Start Claude Desktop again.
5. Ask: "What did my shop sell today?"

## Connect ChatGPT

1. Install the ChatGPT desktop app and sign in with your ChatGPT account.
2. In Rasidu, click **Connect ChatGPT**.
3. Quit the ChatGPT app completely and start it again.
4. Ask: "What did my shop sell today?"

The ChatGPT desktop app and Codex use the same config file, so Codex gets the server too.

If the server does not show, add it by hand. In the ChatGPT app, open **Settings > MCP servers > Add server**, select **STDIO**, and use the command from Rasidu. Both apps can be connected at the same time.

## Connect a different app

1. In Rasidu, click **Copy command** or **Copy JSON**.
2. In the other app, add a local (STDIO) MCP server with this command.

## What the AI app can do

| Tool | Result |
|---|---|
| `sales_summary` | Sales, returns, tax and the split by payment method |
| `search_bills`, `get_bill` | Bills by number and date, and the items of one bill |
| `search_products` | Price, stock and reorder level |
| `low_stock` | Products to order, with a suggested quantity |
| `expiring_lots` | Batches near expiry |
| `list_reports`, `run_report` | The reports of Rasidu, without customer columns |
| `search_suppliers` | Supplier names |
| `list_draft_purchase_orders` | Draft purchase orders |
| `create_draft_purchase_order` | **Makes** one new draft purchase order |

A draft from an AI app has the note "Draft from an AI app". Open **Purchase orders**, check the draft, and mark it as sent. The AI app cannot send an order, receive stock, make a bill or change a record.

## What stays hidden

- Names, phone numbers, addresses, GSTIN and credit of customers.
- Patients and doctors.
- Payment references, notes and reasons. They can have a name in them.
- The report "Customer ageing". It does not run.
- Passwords, PINs and sync settings. No tool reads them.

Staff names and supplier names are not hidden.

## Turn off the access

Turn off the switch on the same page. The next call of each AI app gets a refusal, also when the AI app is open. **Disconnect** removes the entry from the config file of the app. Disconnect the apps before you uninstall Rasidu.

**Last calls** on the page shows the time, the app and the tool. It does not have the questions or the data.

## Problems

| Message or problem | Solution |
|---|---|
| "AI access is off in Rasidu" | Turn on the switch in Rasidu. |
| "The Rasidu database has a different version" | Rasidu has an update. Start Rasidu one time, and then quit and start the AI app. |
| "Rasidu is busy now" | Ask again after a minute. |
| "The file is not valid" on Connect | The config file of the AI app has an error. Rasidu does not change it. Correct the file first. |
| "Needs an update" | Rasidu moved to a different folder. Click **Update**. |
| "closed Windows app container" | See "Microsoft Store" below. |

Each change of a config file makes a backup next to it with the name `<file>.rasidu-backup-<time>`.

### Microsoft Store

The Microsoft Store (MSIX) version of an AI app runs in a closed container. In a container, Windows can make private copies of new files, and this can damage a database. So `rasidu-mcp` starts itself again outside of the container. If this is not possible, it gives the message above and keeps the database closed. In that case, use a version of the AI app that is not from the Microsoft Store.

## For developers

- The code is in `crates/rasidu-mcp`. The program is `rasidu-mcp`, next to `rasidu`.
- The arguments are `--data-dir <folder>` and `--app <claude | chatgpt>`.
- The protocol is JSON-RPC on stdin and stdout, one message on each line. The versions are 2024-11-05 to 2025-11-25 (with `initialize`) and 2026-07-28 (without a handshake).
- `src/report_rules.rs` is the allow-list of report columns. A new report fails a test until you add a rule for it.
- The switch is `ai-access.json` and the call list is `ai-calls.log`, both in the data folder.
- For tests, `RASIDU_AI_CONFIG_HOME` moves all config files of the AI apps below a different folder.
