---
title: ice3proxy pool
description: How many idle ice3proxy connections are kept ready, how the number grows with new streams, and when to change it.
sidebar:
  order: 5
---

When a proxy uses ice3proxy, each of its streams gets a TCP connection of its own. A node keeps a few idle ones ready to each peer, so a new stream takes one at once instead of waiting for a connection to be set up.

| Setting | Default | Range | Where |
| --- | --- | --- | --- |
| Pool | 4 connections | 0 – 64 | Local configuration, `[lane] pool` |

It is set on the machine only; the node restarts itself to apply it:

```sh
sudo i3t set lane-pool 8
```

`i3t status` lists it only when it was changed.

## How it works

When one is taken, the node sets up another at once; that takes about three round trips (telling the peer, the TCP handshake, the TLS handshake). When new streams come faster than that, the pool runs dry, and the next streams either wait for a new connection or use the shared connection instead.

So how many are kept follows the rate of new streams: more when they come fast, rising within a second and falling back over five. The setting is the least kept; at most 64 are.

## How to choose

- The default of 4 suits most proxies.
- **Higher**: when a proxy's new connections come in bursts (a browser opening dozens at once) and the first ones of a burst wait for connections. Each one more is an idle TCP connection at both ends, a little memory and a file descriptor.
- **Lower, or 0**: on very small machines, or with many peers and little ice3proxy traffic. 0 keeps none ready; a connection is set up when a stream needs one, so the first stream waits for it.
