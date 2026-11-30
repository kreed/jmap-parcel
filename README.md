# jmap-parcel

Polls a JMAP mail server for recent emails, extracts package tracking numbers, and submits them to the [Parcel](https://parcelapp.net) API.

This is a personal utility built for a specific setup (Stalwart + Parcel) and published as-is with no support or guarantees.

## Extraction

Messages are scanned in order:

1. Schema.org JSON-LD (`ParcelDelivery` / `trackingNumber`)
2. Carrier tracking URLs (`ups.com`, `fedex.com`, `usps.com`, `dhl.com`, `ontrac.com`, `lasership.com`)
3. Check-digit-validated patterns in message text:
   - UPS (`1Z...`)
   - USPS (20–22 digit IMpb with optional `420` routing prefix, S10 international)
   - FedEx (12-digit Express, 15-digit Ground; requires FedEx + shipping keywords)
   - OnTrac (`C`/`D` + 14 digits; requires OnTrac + shipping keywords)

Before calling `POST /external/add-delivery/`, tracking numbers are deduplicated against the local state file and `GET /external/deliveries/?filter_mode=recent`.

## Configuration

Options can be set via environment variables or CLI flags:

| Env var | Default | Description |
|---|---|---|
| `JMAP_URL` | *(required)* | Base URL of the JMAP server (e.g. `http://stalwart:18081`) |
| `JMAP_USERNAME` | *(required)* | JMAP login |
| `JMAP_PASSWORD` | *(required)* | JMAP password |
| `PARCEL_API_KEY` | *(required unless `DRY_RUN=true`)* | Parcel API key |
| `STATE_PATH` | `/data/state.json` | Persistent JSON state file |
| `LOOKBACK_HOURS` | `48` | Initial lookback window when no state exists |
| `MAILBOXES` | *(all except sent/drafts/trash/junk)* | Comma-separated mailbox roles or names to scan |
| `MAX_EMAILS` | `100` | Maximum emails fetched per run |
| `MAX_ADDS_PER_RUN` | `10` | Cap on Parcel `POST` requests per run |
| `SEND_PUSH_CONFIRMATION` | `true` | Request push confirmation from Parcel when adding a delivery |
| `DRY_RUN` | `false` | Log matches without calling Parcel or updating state |

## Usage

```bash
JMAP_URL=https://mail.example.com \
JMAP_USERNAME=you@example.com \
JMAP_PASSWORD=... \
DRY_RUN=true \
cargo run
```

## Container image

GitHub Actions builds and publishes multi-arch (`linux/amd64`, `linux/arm64`) images to `ghcr.io/kreed/jmap-parcel` on pushes to `main` and `v*` tags.

## License

Dual-licensed under [MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE).
