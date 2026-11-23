- `urdr-xq-exec`: read the system clock only when a query asks for the current
  date or time, and fail with `urdr:NIMP0001` instead of panicking on a platform
  with no clock (WebAssembly in a browser) when the host gives no time.
- `urdr-xslt`: add `TransformOptions::current_datetime`, so a host can supply the
  current date and time to a stylesheet.
