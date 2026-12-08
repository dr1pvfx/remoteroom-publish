# Publishing to remoteroom

The client uses browser authorization with S256 PKCE, a random state, and a short-lived loopback listener. The first-party public client ID is `remoteroom-publish`. The registered callback is `/remoteroom/publish/callback` on a random IPv4 loopback port. The website approves the API v1 resource with read, write and offline scopes. The OS credential store holds the refresh token. Refreshes take an interprocess lock before token rotation.

The canary website is `https://dev.remoteroom.io`. The app includes cloudflared for the dev gateway. Set `RR_SERVER_URL` before launch to select another deployment. HTTPS and loopback HTTP origins are supported. Each origin has its own credential entry. `RR_CONFIG_DIR` creates a separate local profile. `RR_NO_BROWSER=1` prints a browser consent link to standard error. Each sign-in attempt expires after five minutes. Headless workers can receive a scoped bearer token through `RR_ACCESS_TOKEN`.

| Operation | Input | Result |
| --- | --- | --- |
| `login` / `logout` | None | `signed_in` |
| `rooms` | None | `rooms`, an array of room IDs and names |
| `preflight` | `room`, `metadata` | `status`, `shot_id`, `task_id`, `expected_version_id`, `available_tasks` |
| `upload` | Preflight inputs, `output` and confirmed decisions | Server receipt containing `shot`, `task`, `daily`, `media` |

Metadata requires `shot`, `task` and an integer `version`. Upload also requires `origin_path` and the approved `input_colorspace`. If multiple sequences contain the same shot name, set `metadata.sequence_id` to the sequence ID or `root`.

The room's **Colorspace** field records the input used to process the daily. The upload sends it as `mediaMetadata.colorspace`. The daily also records `detected_input_colorspace`, `detected_color_source`, `input_colorspace`, `color_source` and `output_colorspace`. A manual override preserves the original detection. The file's video signal tags describe its encoded output.

| Preflight status | Publish decision |
| --- | --- |
| `ready` | Upload the daily. The server rejects a concurrent duplicate. |
| `missing_shot` | Pass `create_shot: true` and `tasks` with the selected names. The shot and initial tasks are created together. |
| `missing_task` | Pass the target task as the sole entry in `tasks`. |
| `version_exists` | Pass `overwrite: true` and the exact `expected_version_id` shown at preflight. |

The expected version ID identifies the current media revision. Replacing the daily keeps the daily ID and changes its media ID. Guarded replacement uses `PATCH /api/v1/shot-tracker/upload?roomId=...` with a quoted media ID in `If-Match`. It requires a server that supports conditional overwrite. A stale revision returns HTTP 412. A deployment without this method returns HTTP 405. A failed transfer can leave a newly confirmed shot or task in place. Run preflight again after a timeout.
