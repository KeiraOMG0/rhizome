# Store repository for GitHub Pages

A ready layout for publishing Rhizome modules as a signed store repository on GitHub Pages.
Full walkthrough: [docs/MODULE_AUTHORS.md § Publish](../../docs/MODULE_AUTHORS.md#7-publish).

```
rhizome store repo keygen keys/store.key     # once; back it up, never commit it
cp <your signed module APKs> modules/
python publish.py                            # signed index + apks + landing page in docs/
git add docs && git commit && git push        # Settings > Pages: main, /docs
```

Users then add `https://<user>.github.io/<repo>/` with the public key from
`docs/public-key.txt`.
