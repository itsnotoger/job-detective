/**
 * global.d.ts — thin aggregator for the frontend's ambient type declarations.
 *
 * The declarations themselves live in per-concern files under `types/`,
 * mirroring the JS module that defines each global (see each concern file's
 * header). This file only pulls them into the program; the JS files keep
 * referencing `./global.d.ts` as before, and triple-slash references are
 * transitive, so every concern file is visible to all of them.
 */

/// <reference path="./types/core.d.ts" />
/// <reference path="./types/app.d.ts" />
/// <reference path="./types/sidebar.d.ts" />
/// <reference path="./types/background.d.ts" />
/// <reference path="./types/insights.d.ts" />
/// <reference path="./types/applications.d.ts" />
/// <reference path="./types/applications_fields.d.ts" />
/// <reference path="./types/applications_joblink.d.ts" />
/// <reference path="./types/calibration.d.ts" />
/// <reference path="./types/conversation.d.ts" />
/// <reference path="./types/conversation_validation.d.ts" />
/// <reference path="./types/conversation_continue.d.ts" />
/// <reference path="./types/multi_input_bar.d.ts" />
/// <reference path="./types/generations.d.ts" />
/// <reference path="./types/runwire.d.ts" />
/// <reference path="./types/translations.d.ts" />
/// <reference path="./types/render_core.d.ts" />
/// <reference path="./types/render_turn.d.ts" />
/// <reference path="./types/render_cards.d.ts" />
/// <reference path="./types/render_ladder.d.ts" />
/// <reference path="./types/notices.d.ts" />
/// <reference path="./types/tree.d.ts" />
/// <reference path="./types/branching.d.ts" />
/// <reference path="./types/utils.d.ts" />
/// <reference path="./types/table.d.ts" />
