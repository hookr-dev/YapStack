### Changed
- **If you host a relay:** sign-in limits group addresses by network. Starting a sign-in, changing the password, pushing and declining a device now count an IPv6 client as its /64, like signing in already did. Each limit keeps track of at most 100,000 clients at a time, and clears out old entries at most every 10 seconds.
