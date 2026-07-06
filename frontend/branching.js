/**
 * Branching operations: branchMessage, forkConversation, navigateBranch.
 *
 * This module uses a local `branching` flag to debounce rapid branch operations.
 * It is NOT stored in the shared state because it is a transient debounce flag,
 * not persistent application state.
 */

import { state } from './state.js';
import { api } from './config.js';
import { buildTree, extendToLeaf } from './tree.js';
import { renderTree } from './tree.js';
import { appendMessage } from './render.js';
import { showError, hideError } from './render.js';
import { showConversation } from './conversation.js';

const { messageById, activePath, isSending } = state;

let currentConversationId = null;

/**
 * Debounce flag for branching operations.
 * Local to this module — not shared state.
 */
let branching = false;

/**
 * Set the current conversation ID.
 * @param {string} id
 */
export function setConversationId(id) {
    currentConversationId = id;
}

/**
 * Branch from a message, creating a new variant.
 * @param {string} messageId
 */
async function branchMessage(messageId) {
    const convIdInput = document.getElementById('current-conversation-id');
    const messageEl = document.querySelector(`[data-msg-id="${messageId}"]`);
    const branchBtn = messageEl?.querySelector('.branch-btn-toolbar');

    if (!convIdInput.value || !messageId || isSending.value || branching) return;

    branching = true;
    isSending.value = true;

    if (branchBtn) {
        branchBtn.disabled = true;
        branchBtn.innerText = 'Branching...';
    }

    const branchFn = () => branchMessage(messageId);

    try {
        const response = await fetch(api(`/conversations/${convIdInput.value}/branch`), {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ message_id: messageId }),
        });

        if (!response.ok) {
            let errMsg = `HTTP ${response.status}`;
            try {
                const errData = await response.json();
                errMsg = errData.details || errData.error || errMsg;
            } catch {
                errMsg = await response.text().then(t => t.trim() || errMsg);
            }
            // Handle SQLite lock errors specifically.
            if (errMsg.includes('database is locked')) {
                showError(messageId, "Database is busy. Please wait a moment and try again.", branchFn);
            } else {
                showError(messageId, "Failed to branch message:\n" + errMsg, branchFn);
            }
            return;
        }

        hideError(messageId);
        const data = await response.json();

        // Add new assistant message to local state.
        messageById[data.assistant_message_id] = {
            role: 'assistant',
            content: data.reply,
            variant: data.variant,
            parent_id: data.parent_message_id,
        };

        // Update activePath from the response's selected_path_variants.
        if (Array.isArray(data.selected_path_variants)) {
            activePath.length = 0;
            activePath.push(...data.selected_path_variants.map(pair => pair[0]));
        } else {
            // Fallback: replace target with new message on path.
            const targetIdx = activePath.indexOf(messageId);
            if (targetIdx >= 0) {
                const prefix = activePath.slice(0, targetIdx);
                activePath.length = 0;
                activePath.push(...prefix, data.assistant_message_id);
            } else {
                activePath.push(data.assistant_message_id);
            }
        }

        // Rebuild tree before any code reads childrenByParent.
        buildTree();

        // Count total branches for the new message.
        const newMsg = messageById[data.assistant_message_id];
        let totalBranches = 1;
        if (newMsg.parent_id) {
            const branches = new Set();
            for (const m of Object.values(messageById)) {
                if (m.parent_id === newMsg.parent_id && m.role === 'assistant') {
                    branches.add(m.variant);
                }
            }
            totalBranches = branches.size;
        }

        // Render the new message.
        appendMessage('assistant', data.reply, data.assistant_message_id, data.variant, activePath.length - 1, true, totalBranches);

        // Re-render.
        renderTree();
    } catch (err) {
        showError(messageId, "Failed to branch message:\n" + (err.message || 'Unknown error'), branchFn);
    } finally {
        isSending.value = false;
        branching = false;
        if (branchBtn) {
            branchBtn.disabled = false;
            branchBtn.innerText = 'Branch';
        }
    }
}

/**
 * Fork a conversation from a message, creating a new conversation.
 * @param {string} messageId
 */
async function forkConversation(messageId) {
    const convIdInput = document.getElementById('current-conversation-id');
    if (!convIdInput.value || !messageId || isSending.value) return;

    isSending.value = true;

    const messageEl = document.querySelector(`[data-msg-id="${messageId}"]`);
    const retryFn = () => forkConversation(messageId);

    try {
        const response = await fetch(api(`/conversations/${convIdInput.value}/fork`), {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({ forking_point_id: messageId })
        });

        if (!response.ok) {
            let errMsg = `HTTP ${response.status}`;
            try {
                const errData = await response.json();
                errMsg = errData.details || errData.error || errMsg;
            } catch {
                errMsg = await response.text().then(t => t.trim() || errMsg);
            }
            console.error('forkConversation failed:', errMsg);
            showError(messageId, "Failed to fork conversation:\n" + errMsg, retryFn);
            return;
        }

        hideError(messageId);

        const data = await response.json();

        // Update the hidden input with the new conversation ID.
        convIdInput.value = data.id;
        currentConversationId = data.id;

        // Clear local message state.
        for (const key in messageById) {
            delete messageById[key];
        }
        activePath.length = 0;

        // Navigate to the new conversation.
        await showConversation(data.id, '');
    } catch (err) {
        console.error(err);
        showError(messageId, "Failed to fork conversation:\n" + (err.message || 'Unknown error'), retryFn);
    } finally {
        isSending.value = false;
    }
}

/**
 * Navigate to a sibling branch by index offset.
 * @param {string} messageId — the message to navigate from
 * @param {number} direction — -1 for previous, 1 for next
 */
function navigateBranch(messageId, direction) {
    if (!currentConversationId || !messageId || isSending.value || branching) return;

    const msg = messageById[messageId];
    if (!msg || !msg.parent_id) return;

    const siblings = [];
    for (const m of Object.values(messageById)) {
        if (m.parent_id === msg.parent_id) {
            siblings.push(m);
        }
    }
    siblings.sort((a, b) => a.variant - b.variant);
    if (siblings.length < 2) return;

    const currentIndex = siblings.findIndex(m => m.id === messageId);
    const newIdx = (currentIndex + direction + siblings.length) % siblings.length;
    const newSibling = siblings[newIdx];

    // Walk up from target to root to build new path.
    const newPath = [];
    let currentId = newSibling.id;
    while (currentId) {
        newPath.unshift(currentId);
        const m = messageById[currentId];
        if (!m || !m.parent_id) break;
        currentId = m.parent_id;
    }

    // Update activePath.
    activePath.length = 0;
    activePath.push(...newPath);

    // Re-render.
    renderTree();
}

export { branchMessage, forkConversation, navigateBranch };
