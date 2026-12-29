# Changelog

All notable changes to this project will be documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.0.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [1.2.1] - 2026-12-29

### Bug Fixes

- *(tasks,lists)* Raise list limit to 200, cascade list project moves to tasks, and invalidate caches (#32) ([`a022524`](https://github.com/wilsonborba/tasks_api/commit/a02252445ca046d9478bdb6f6a2c9bcd1b447da0))

### Other Changes

- Merge branch 'main' into development ([`f35ef05`](https://github.com/wilsonborba/tasks_api/commit/f35ef05382b803ef82ae236324d5a02f5d43658a))
- Merge branch 'main' into feature/main ([`6f1e0aa`](https://github.com/wilsonborba/tasks_api/commit/6f1e0aa9ebf6378e2c44441625edff15cfee6809))

### Miscellaneous Tasks

- *(gitflow)* Merge feature/32-linkage-cascade-and-page-limit into feature/main ([`354ad3c`](https://github.com/wilsonborba/tasks_api/commit/354ad3cbc16368f6fee696611d71352c48d43242))
- *(gitflow)* Promote feature/main to development for v1.2.1 ([`20440f9`](https://github.com/wilsonborba/tasks_api/commit/20440f958aa53953f8ee9435c3ee99a307a64578))
## [1.2.0] - 2026-12-29

### Features

- *(tasks)* Allow moving tasks across authorized workspaces via PATCH /tasks/{id} ([`879517c`](https://github.com/wilsonborba/tasks_api/commit/879517c3450d7d25e3bda9f18be28afa569cb2ad))
- *(workspaces)* Protect app-integration workspaces and default lists from deletion ([`c317e03`](https://github.com/wilsonborba/tasks_api/commit/c317e0362265b243331e0eb05b8654a443ffed74))
- *(drafts)* Add closed-catalog endpoint, paginated task search, and schema v3 hierarchy apply (#31) ([`08c337a`](https://github.com/wilsonborba/tasks_api/commit/08c337a326ff6a789224fcb3ad00516ee32eb306))

### Bug Fixes

- *(dal)* Replace LEFT JOIN workspace_members with EXISTS to prevent row duplication ([`86b0293`](https://github.com/wilsonborba/tasks_api/commit/86b0293b4ab8f79fa918834eb72b75c3c5343bda))
- *(downloads)* Validate If-Range before serving partial byte ranges ([`9147b18`](https://github.com/wilsonborba/tasks_api/commit/9147b18825bf2f37e3b5b0c17f336aa873aa59fc))
- *(workspaces)* Enforce idempotent per-user app team workspace creation across UUID formats ([`5e9a76a`](https://github.com/wilsonborba/tasks_api/commit/5e9a76a5c26a13d301da30b9bfb0dfad1a929d5a))
- *(tasks)* Cascade workspace, project, list, attachments, and comments recursively to descendant subtasks on parent move ([`9d6257e`](https://github.com/wilsonborba/tasks_api/commit/9d6257e7bef84139ed2f5c28bf92eb93c0ad855f))

### Other Changes

- Merge branch 'main' into development ([`06a3152`](https://github.com/wilsonborba/tasks_api/commit/06a31527067d9c05d606b1c182b5baaaf518af53))
- Merge branch 'main' into development ([`2b61343`](https://github.com/wilsonborba/tasks_api/commit/2b6134302932249f026868b6e4ce473d4e9d76d9))
- Merge branch 'main' into development ([`0bc93c6`](https://github.com/wilsonborba/tasks_api/commit/0bc93c602e172e58bdd2ca9c3ae3716d50b47c77))
- Merge branch 'main' into development ([`63e9df8`](https://github.com/wilsonborba/tasks_api/commit/63e9df814eec2585ec1c3f79c5f46248d341f3f7))
- Support project_id updates on workspace lists while protecting default lists ([`dc9930b`](https://github.com/wilsonborba/tasks_api/commit/dc9930b71adb698659a89854408369b0f72e10ac))
- Merge branch 'main' into development ([`8ce36d0`](https://github.com/wilsonborba/tasks_api/commit/8ce36d0ee73e08bae4dc022b709262bfbf299b38))
- Merge branch 'main' into development ([`66324f0`](https://github.com/wilsonborba/tasks_api/commit/66324f0b3b90750035adce43937e1c9549e976db))
- Merge branch 'main' into development ([`6045329`](https://github.com/wilsonborba/tasks_api/commit/60453295bc140a1f4ccb02e7424df78cca54c52f))
- Merge branch 'main' into feature/main ([`1dc3c84`](https://github.com/wilsonborba/tasks_api/commit/1dc3c84519248f818d3958a046a9db58aea9f460))
- Merge branch 'feature/31-ai-catalog-search-drafts-v3' into feature/main ([`12cdd50`](https://github.com/wilsonborba/tasks_api/commit/12cdd5018e698b03b0bd8ce0a4a1360b8b553cdb))
- Merge branch 'feature/main' into development ([`30feac5`](https://github.com/wilsonborba/tasks_api/commit/30feac517e0c52c43133447832b51b369950729d))
- Merge branch 'release/v1.2.0' ([`8cb6456`](https://github.com/wilsonborba/tasks_api/commit/8cb645650f4431f81ddd8abbb86153b630908668))

### Miscellaneous Tasks

- *(gitflow)* Synchronize development with v1.1.1 ([`cc67a73`](https://github.com/wilsonborba/tasks_api/commit/cc67a738f4acbe460f84b6fb2f30f0ebf13c5725))
- *(gitflow)* Back-merge v1.1.0 into feature/main ([`f185188`](https://github.com/wilsonborba/tasks_api/commit/f18518894bb3b7e45a83913d77b8329790a21502))
- *(release)* Prepare v1.2.0 ([`3ba9a6d`](https://github.com/wilsonborba/tasks_api/commit/3ba9a6df24ba6fb93ec3d75d2e05a77a4aed9ccb))
## [1.1.1] - 2026-12-27

### Bug Fixes

- *(workspaces)* Normalize hyphenated and unhyphenated user_uuid_id matching (v1.1.1) ([`79484be`](https://github.com/wilsonborba/tasks_api/commit/79484becff27ce3117ff0b17dc5b9a4ee4995ffa))

### Other Changes

- Merge pull request #30 from wilsonborba/fix/29-normalize-uuid-workspace-matching

fix(workspaces): normalize hyphenated and unhyphenated user_uuid_id matching (v1.1.1) ([`a932294`](https://github.com/wilsonborba/tasks_api/commit/a9322949c09295683478568e9516db19439390d6))

### Miscellaneous Tasks

- *(gitflow)* Back-merge v1.1.0 into development ([`cc01cb4`](https://github.com/wilsonborba/tasks_api/commit/cc01cb4898f0a52ea127e85ad6e8e861425119b9))
- *(release)* Publish tasks_api v1.1.1 ([`7f5ab38`](https://github.com/wilsonborba/tasks_api/commit/7f5ab38ae21d671a5e89468044f55e277b48ea96))
## [1.1.0] - 2026-12-27

### Features

- *(downloads)* Add unified 4-platform FSM and GitHub Releases download proxy ([`1dd22cc`](https://github.com/wilsonborba/tasks_api/commit/1dd22cc983f4a8c8b0dab128fc4251c68271c1c0))

### Other Changes

- Merge pull request #28 from wilsonborba/feature/27-proxied-app-downloads

feat(downloads): add unified 4-platform FSM and GitHub Releases download proxy ([`efdd278`](https://github.com/wilsonborba/tasks_api/commit/efdd27827f60845feab8bdf2451554820007c029))

### Miscellaneous Tasks

- *(gitflow)* Back-merge v1.0.0 into development ([`3a4401f`](https://github.com/wilsonborba/tasks_api/commit/3a4401f9d8254be1e2595abf59f3dcfa8d890e0e))
- *(gitflow)* Back-merge v1.0.0 into feature/main ([`737f1af`](https://github.com/wilsonborba/tasks_api/commit/737f1afdd058a68f1c030c4b6e651f12996bd7d0))
- *(release)* Prepare v1.1.0 ([`2ffd4dc`](https://github.com/wilsonborba/tasks_api/commit/2ffd4dcaad774310d50006621fa21e2c224494b4))
- *(gitflow)* Promote feature/main to development for v1.1.0 ([`b4f786e`](https://github.com/wilsonborba/tasks_api/commit/b4f786e2de8da7e7a58f0d405221862db6b289c1))
- *(release)* Release v1.1.0 ([`d22a00f`](https://github.com/wilsonborba/tasks_api/commit/d22a00f97f68c419a1228b000178a6b3a66b2a77))
## [1.0.0] - 2026-12-26

### Features

- *(core)* Bootstrap Rust DDD skeleton, logging, and operational endpoints ([`ebdf2b0`](https://github.com/wilsonborba/tasks_api/commit/ebdf2b035c28745479a353513e642264f3281b7f))
- *(auth)* Implement gateway x-uuid context, app keys, and cross-app policy ([`b1e554b`](https://github.com/wilsonborba/tasks_api/commit/b1e554b9be1abf01dfcf2bdea15403fe90c7cadd))
- *(storage)* Add migrations, versioned schema guardrail, store adapters, and ops scripts ([`9d65c6d`](https://github.com/wilsonborba/tasks_api/commit/9d65c6dfdc3eb4b1e8072e15710a7ef46a879330))
- *(workspaces)* Implement workspaces, RBAC members, invite links, and list groups ([`66ce782`](https://github.com/wilsonborba/tasks_api/commit/66ce782411bef761316e8e97d6e2bc5aaffdaf9f))
- *(tasks)* Implement simple To Do CRUD, subtasks, smart views, cache, and attachments ([`67f8e1b`](https://github.com/wilsonborba/tasks_api/commit/67f8e1b4a18304ae8b73503657ed3b794e9fecf9))
- *(schedules)* Implement flexible schedules, horizons, and reminders dispatcher ([`12d7b79`](https://github.com/wilsonborba/tasks_api/commit/12d7b79063ed75118354024084fdde423569b457))
- *(planning)* Add private focus roles and separate optional goals ([`9626298`](https://github.com/wilsonborba/tasks_api/commit/962629867cfa5e8803edc1f4a93a2b452a73ff46))
- *(public)* Add explicit public task sharing with strict allowlist ([`96f7ab5`](https://github.com/wilsonborba/tasks_api/commit/96f7ab58fe14cd549e6f716a35ff0d43bea15e16))
- *(drafts)* Add synchronized ai_task_drafts API and expiry worker ([`d9b4e28`](https://github.com/wilsonborba/tasks_api/commit/d9b4e28f0d44e6b1d8571b659affa02dbfc4e697))
- *(structured)* Add projects, sections, flags, tags, promotion, and custom schemas ([`613c95b`](https://github.com/wilsonborba/tasks_api/commit/613c95b1f6f2ec3559be1b2397e29a3d5e503834))
- *(collaboration)* Implement workspace agents, assignees, dependencies, comments, activity log, and external links ([`6993592`](https://github.com/wilsonborba/tasks_api/commit/6993592364c40b09f0f9cfebcc79824c60942558))
- *(planning-pro)* Implement cycles, milestones, saved views, events, and signed webhooks ([`ed1aaf2`](https://github.com/wilsonborba/tasks_api/commit/ed1aaf2f2dd809434774040bccc80a7ed69faf4b))

### Bug Fixes

- *(auth)* Enforce app-team isolation, member write roles, and non-optional owner_app_id ([`f999910`](https://github.com/wilsonborba/tasks_api/commit/f999910fc8f95dd880e81b63f46170dab9ed6259))
- *(workspaces)* Redact invite tokens in logs and enforce cross-app invite isolation ([`6e764aa`](https://github.com/wilsonborba/tasks_api/commit/6e764aa0a84e8f30f056690b67fbb09fb364f037))
- *(structured)* Preserve existing custom_fields across todo edits after demotion ([`f0b5354`](https://github.com/wilsonborba/tasks_api/commit/f0b5354f06ab29156e38c9e0f3202b7caa7871d6))

### Other Changes

- Merge pull request #14 from wilsonborba/feature/1-core-skeleton

feat(core): bootstrap Rust DDD skeleton, logging, and operational endpoints ([`658c380`](https://github.com/wilsonborba/tasks_api/commit/658c3808efce4dce4545371eb1fc5e5ce91615ca))
- Merge pull request #15 from wilsonborba/feature/2-auth-actor-context

feat(auth): implement gateway x-uuid context, app keys, and cross-app policy ([`e141865`](https://github.com/wilsonborba/tasks_api/commit/e1418651a9e6a7cec0161064486082b9cbb3a014))
- Merge pull request #16 from wilsonborba/feature/3-storage-guardrail-adapters

feat(storage): add migrations, versioned schema guardrail, store adapters, and ops scripts ([`830e0ca`](https://github.com/wilsonborba/tasks_api/commit/830e0ca2e8b3df732619d2fd630eeb9912a3e010))
- Merge pull request #17 from wilsonborba/feature/4-workspaces-rbac-invites-lists

feat(workspaces): implement workspaces, RBAC members, invite links, and list groups ([`6c7e77d`](https://github.com/wilsonborba/tasks_api/commit/6c7e77d3d5303b5cfaf1272a54a253fc3d0a2a89))
- Merge pull request #18 from wilsonborba/feature/5-simple-todo-crud-cache-fsm

feat(tasks): implement simple To Do CRUD, subtasks, smart views, cache, and attachments ([`6c9acc7`](https://github.com/wilsonborba/tasks_api/commit/6c9acc79aa7576b1c0352661e5bb988867f8b62c))
- Merge pull request #19 from wilsonborba/feature/6-schedules-horizons-reminders

feat(schedules): implement flexible schedules, horizons, and reminders dispatcher ([`a1c971b`](https://github.com/wilsonborba/tasks_api/commit/a1c971bad08a2cd608e1eb28ed0712f0ac518e5c))
- Merge pull request #20 from wilsonborba/feature/7-roles-and-goals

feat(planning): implement private focus roles and separate optional goals ([`0eae6d3`](https://github.com/wilsonborba/tasks_api/commit/0eae6d36b049c846052e9e4468f834c6360fb06d))
- Merge pull request #21 from wilsonborba/feature/8-public-task-sharing

feat(public): implement explicit public task sharing with strict allowlist ([`82ff531`](https://github.com/wilsonborba/tasks_api/commit/82ff5315f89a5a03c87a8fab55a51ed2f1000e0e))
- Merge pull request #22 from wilsonborba/feature/9-ai-task-drafts

feat(drafts): implement synchronized ai_task_drafts API and expiry worker ([`39a71d1`](https://github.com/wilsonborba/tasks_api/commit/39a71d1d967c4ce8dd80e70d44b11e8d5e6e7d0d))
- Merge pull request #23 from wilsonborba/feature/10-plane-slim-migration

chore(migration): add Plane Slim read-only export, import CLI, and runbook ([`1a95425`](https://github.com/wilsonborba/tasks_api/commit/1a9542551ee842437581f37446e0a0b446d80e49))
- Merge pull request #24 from wilsonborba/feature/11-structured-projects-flags-schemas

feat(structured): implement Projects, Sections, flags, tags, promotion, and custom schemas ([`3ca4ab6`](https://github.com/wilsonborba/tasks_api/commit/3ca4ab658a94b8d95914d9f2981f4c09e0c19c32))
- Merge pull request #25 from wilsonborba/feature/12-collaboration-and-workspace-agents

feat(collaboration): add workspace agents, assignees, dependencies, comments, activity log, and external links ([`f301909`](https://github.com/wilsonborba/tasks_api/commit/f301909caed3babd14f86ad85b90177fa2dd8a8c))
- Merge pull request #26 from wilsonborba/feature/13-cycles-milestones-views-events

feat(planning-pro): implement cycles, milestones, saved views, events, and signed webhooks ([`07d9e55`](https://github.com/wilsonborba/tasks_api/commit/07d9e55bdeeaa41fa6836bd1a4f8edcbb5806f58))

### Miscellaneous Tasks

- *(repo)* Initialize tasks_api repository with Apache-2.0 and GitFlow baseline ([`4098d96`](https://github.com/wilsonborba/tasks_api/commit/4098d9629e88b61dea469f33c2f5c4f30ad770f4))
- *(migration)* Add Plane Slim read-only export, import CLI, and runbook ([`82998e7`](https://github.com/wilsonborba/tasks_api/commit/82998e7e65889cb9f466dedfb90d878c18ce0330))
- *(gitflow)* Promote feature/main to development for v1.0.0 ([`0315e6a`](https://github.com/wilsonborba/tasks_api/commit/0315e6a76295aef0ee145d12c98b10ffd43a73b1))
- *(release)* Prepare v1.0.0 ([`57cc0f0`](https://github.com/wilsonborba/tasks_api/commit/57cc0f0c970e3a5edb2b77c4e985c8d43221b7ea))
- *(release)* Publish v1.0.0 ([`b8fe7bc`](https://github.com/wilsonborba/tasks_api/commit/b8fe7bc7961119ed4a28870b27353d95ebf23229))
<!-- generated by git-cliff -->
