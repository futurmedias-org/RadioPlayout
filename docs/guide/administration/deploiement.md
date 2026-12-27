# Deploy a new server version

**English** · [Français](deploiement.fr.md)

A new server version is a new container image. The server stops cleanly (track position noted, lock released), the schema is migrated before the next start, and the air **resumes the track at its position** after a few seconds.

## Version number

- The server, the studio app, the image and the chart share the version in `Directory.Build.props`. A `vX.Y.Z` tag publishes the image `ghcr.io/futurmedias-org/radio-server` and the chart with the same number.
- The API contract says which studio app talks with which server (see [Common rules](../../api.md#common-rules)). The server itself picks up the studio app version that goes with it: see [Publish a studio app version](publication-poste.md).

## Deploy

1. **Back up the database.** Migrations cannot be undone. See [Backups and rollback](sauvegardes.md).
2. **Read the release notes**, and avoid the minutes before a fixed time.
3. **Switch to the new image:**

   ```bash
   # Kubernetes: image.tag in the values file, always in quotes (an all-digits commit would be read as a number)
   helm upgrade radio-server deploy/helm/radio-server -n radio -f ma-radio.yaml

   # Docker Compose
   docker compose pull && docker compose up -d     # or --build for an image built from the sources
   ```

> [!NOTE]
> **A few seconds off the air**: stop, image pull if it is not cached, start. Pre-pulling the image on the node shortens the cut. On Kubernetes, the `Recreate` strategy stops the old pod before knowing whether the new one starts: check that the image launches before
> a sensitive upgrade. With the fallback stream, listeners only hear a silence of less than one second.

A configuration change also restarts the pod. Icecast, MariaDB and the fallback stream do not follow the server version. Never change `image.tag` and `secours.image.tag` in the same `helm upgrade`.

## After the deployment

- The log (`kubectl -n radio logs -f deploy/radio-server -c radio-server`, or `docker compose logs -f radio-server`): no repeated warning.
- `helm test radio-server -n radio`, or `/api/health` answering `"status":"Ok"`.
- If the version changes scheduling, go through the regeneration procedure described in its notes: hours that are already generated do not change by themselves.

## Rollback

`helm rollback` restores the previous image and values, but not the schema. If the new version migrated the database, restore the backup taken at step 1, with the server stopped. On Compose: the previous image, then the same restore.
