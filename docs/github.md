# Deploying from GitHub

Deploy the app from your computer first, so the server has its environment variables. Then, in the folder that has its `goshen.toml`, run:

```bash
goshen connect
```

You need the [GitHub CLI](https://cli.github.com), signed in as someone who can change the repo's settings. The command:

1. Makes a key for this app and adds it to the server.
2. Saves the key in the repo's GitHub secrets as `GOSHEN_DEPLOY_KEY`.
3. Writes `.github/workflows/deploy.yml`.

Commit the workflow and push. From then on, pushes to the main branch deploy the app. To run your tests first, add them to the workflow before the `goshen deploy` step.

## Several apps in one repo

Run the command in each app's folder. Each app gets its own key and its own workflow, such as `deploy-shop.yml` and `GOSHEN_DEPLOY_KEY_SHOP`.

An app deploys when something changes in the folder it builds from, which is its own unless `goshen.toml` sets `context`. If that's the whole repo, every push deploys the app. To deploy less often, add [`paths`](https://docs.github.com/en/actions/reference/workflows-and-actions/workflow-syntax#onpushpull_requestpull_request_targetpathspaths-ignore) to its workflow.

## What the key can do

The key deploys this one app. It can't open a shell on the server, delete a database's data, connect the app to another app's database or change its environment variables. A deploy that would need one of those, or that moves the app to another domain, stops and asks you to run it from your computer.

Anyone who can push to the main branch can deploy, and the code they push runs with the app's variables and databases.

## Change an environment variable

Edit `.env.production` on your computer and run `goshen deploy`. If the file isn't there, `goshen variables` gets it from the server. Later deploys from GitHub keep the new values.

## If GitHub can't reach the server

GitHub's machines connect to your server over SSH. If its SSH port is only open to a private network, such as Tailscale or WireGuard, add a step before `goshen deploy` that joins that network.

## Replace or remove the key

Run `goshen connect` again to replace the key. Do that too after changing the app's name or server, or after updating Goshen.

`goshen delete` removes the app and its key from the server. To remove only the key, delete the line ending in `goshen-deploy-my-app` from `~/.ssh/authorized_keys` on the server, with your app's name in place of `my-app`. Then delete the workflow and the secret it uses.
