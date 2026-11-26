- `urdr-server`: the server sends Studio's preview page
  (`/studio/preview.html`) with a policy of its own, letting Studio frame
  it and the stylesheet output it shows load its styles, images and
  fonts from the web, while running none of the output's scripts
  (decision `preview-page`). Studio's other pages keep their policy and
  still cannot be framed.
