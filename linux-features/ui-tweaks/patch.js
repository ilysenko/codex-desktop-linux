"use strict";

const sidebarProjectName = require("./patches/sidebar-project-name.js");
const uiFontSize = require("./patches/ui-font-size.js");
const modelPickerModelList = require("./patches/model-picker-model-list.js");
const reasoningEffortLabels = require("./patches/reasoning-effort-labels.js");
const dockIcon = require("./patches/dock-icon.js");
const suggestedPrompts = require("./patches/suggested-prompts.js");
const customFontInput = require("./patches/custom-font-input.js");
const selectedTextMoreDetails = require("./patches/selected-text-more-details.js");
const selectedTextAnnotationSubmit = require("./patches/selected-text-annotation-submit.js");

function patchesFrom(...modules) {
  return modules.flatMap((moduleExports) =>
    Array.isArray(moduleExports?.descriptors) ? moduleExports.descriptors : [],
  );
}

function normalizeCurrentCustomFontLabel(source) {
  const clean = '{id:"settings.general.appearance.chromeTheme.customFontValue",defaultMessage:"Use custom font value"}';
  const current = source.split(clean).length - 1;
  if (current === 0) return source;
  if (current !== 1) throw Error(`Expected one current custom-font label, found ${current}`);
  return source.replace(clean,
    '{id:"settings.general.appearance.chromeTheme.customFontValue",defaultMessage:"Use custom font value",' +
    'description:"Use a custom CSS font value"}');
}

function currentCustomFontDescriptor() {
  const legacy = customFontInput.descriptors[0];
  return {
    ...legacy,
    assetMatch: (source) => customFontInput.fontPickerContract(normalizeCurrentCustomFontLabel(source)) != null,
    apply(source, context) {
      return customFontInput.applyCustomFontInputPatch(normalizeCurrentCustomFontLabel(source), context);
    },
  };
}

module.exports = {
  descriptors: patchesFrom(
    sidebarProjectName,
    uiFontSize,
    modelPickerModelList,
    reasoningEffortLabels,
    dockIcon,
    suggestedPrompts,
    { descriptors: [currentCustomFontDescriptor()] },
    selectedTextMoreDetails,
    selectedTextAnnotationSubmit,
  ),
};
