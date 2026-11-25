- `clients/studio`: publish a project folder, or the whole project, to a
  collection with one click (MOD-03, decision `module-imports`). Studio
  lists the new and changed files and any conflicts first, stores each
  with `create` mode or the version its last publish left, and leaves a
  document someone else changed alone unless you choose to replace it.
  The mapping is kept with the project and in `.urdr-project.json`, so it
  survives export, import and opening the folder again.
