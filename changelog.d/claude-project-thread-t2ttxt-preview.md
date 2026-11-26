- `studio`: **Preview** of an HTML output now shows the page as a
  browser would, with its styles, images and fonts from the web, in a
  preview page of its own whose policy runs none of the output's scripts
  (decision `preview-page`). Studio's own policy stays as it is; where
  the host does not let the preview page be framed, the output is shown
  inline as before. While an output is previewed, the stylesheet runs
  again as you edit it, its Source tab or a project file, and the page
  follows. **Preview with its stylesheet**, in an XML tab's right-click
  menu, opens the stylesheet the document's `xml-stylesheet` instruction
  names, with the document as its Source, and previews the result.
- `desktop`: the app serves Studio's preview page on a scheme of its own,
  `urdr-preview`, so the preview shows web styles in the app too.
