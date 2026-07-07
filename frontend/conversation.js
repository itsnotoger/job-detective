/**
 * Conversation management: show, send, delete.
 */


/**
 * Show a conversation by ID.
 * @param {string} conversationId
 * @param {string} modelId
 */
async function showConversation(conversationId, modelId) {
    if (isFetchingConversation.value) return;
    isFetchingConversation.value = true;

    const convIdInput = document.getElementById('current-conversation-id');
    const modelIdInput = document.getElementById('current-model-id');
    const modelSelect = document.getElementById('model-select');
    const headerInfo = document.getElementById('header-info');

    convIdInput.value = conversationId;
    if (modelId && modelId.trim()) {
        modelIdInput.value = modelId;
        for (let i = 0; i < modelSelect.options.length; i++) {
            if (modelSelect.options[i].value === modelId) {
                modelSelect.selectedIndex = i;
                break;
            }
        }
    } else {
        modelIdInput.value = '';
    }

    // Update active state in sidebar
    document.querySelectorAll('#sidebar-list li').forEach(li => li.classList.remove('active'));
    const activeItem = document.querySelector(`#sidebar-list li[data-conv-id="${conversationId}"]`);
    if (activeItem) {
        activeItem.classList.add('active');
    }

    // Load conversation history
    clearMessages();
    headerInfo.innerText = `Conversation: ${conversationId.slice(0, 8)}`;

    try {
        const response = await fetch(window.api(`/conversations/${conversationId}`));
        if (!response.ok) {
            let errMsg = `HTTP ${response.status}`;
            try {
                const errData = await response.json();
                errMsg = errData.details || errData.error || errMsg;
            } catch {
                errMsg = await response.text().then(t => t.trim() || errMsg);
            }
            appendError("Failed to load conversation:\n" + errMsg);
            console.error('showConversation failed:', errMsg);
            return;
        }
        const data = await response.json();

        // Build activePath from selected_path_variants: [[id, variant], ...].
        activePath.length = 0;
        if (Array.isArray(data.selected_path_variants)) {
            activePath.push(...data.selected_path_variants.map(pair => pair[0]));
        }

        for (const key of Object.keys(messageById)) {
            delete messageById[key];
        }
        if (data.messages && Array.isArray(data.messages)) {
            data.messages.forEach(msgRow => {
                messageById[msgRow.id || ''] = {
                    id: msgRow.id || '',
                    role: msgRow.role,
                    content: msgRow.content,
                    variant: msgRow.variant || 1,
                    parent_id: msgRow.parent_message_id || null,
                };
            });

            // Build the tree from all messages.
            buildTree();

            // Render the flat list of messages on activePath.
            if (activePath.length > 0) {
                renderTree();
            } else if (data.messages.length > 0) {
                appendError("This conversation has no messages on the active path.");
            }
        }
    } catch (err) {
        appendError("Error loading conversation:\n" + (err.message || 'Unknown error'));
        console.error('showConversation failed:', err);
    } finally {
        isFetchingConversation.value = false;
    }
}

/**
 * Send a message to the current conversation.
 * @param {string} text
 */
async function sendMessage(text) {
    const convIdInput = document.getElementById('current-conversation-id');
    const modelSelect = document.getElementById('model-select');
    const headerInfo = document.getElementById('header-info');
    const messageInput = document.getElementById('message-input');

    const conversationId = convIdInput.value;
    if (!conversationId || isSending.value) return;

    isSending.value = true;
    messageInput.value = '';

    try {
        const url = window.api('/');
        // parent_id: last message on active path, or null for new conversations.
        const parentId = activePath.length > 0 ? activePath[activePath.length - 1] : null;
        const response = await fetch(url, {
            method: 'POST',
            headers: { 'Content-Type': 'application/json' },
            body: JSON.stringify({
                message: text,
                conversation_id: conversationId || null,
                model_id: modelSelect.value,
                parent_id: parentId,
            })
        });

        if (!response.ok) {
            let errMsg = `HTTP ${response.status}`;
            try {
                const errData = await response.json();
                errMsg = errData.details || errData.error || errMsg;
            } catch {
                errMsg = await response.text().then(t => t.trim() || errMsg);
            }
            appendError("Failed to send message:\n" + errMsg);
            console.error('sendMessage failed:', errMsg);
            return;
        }

        const data = await response.json();

        // Validate response has expected fields — fail loudly if not.
        if (!data.conversation_id || !data.user_message_id || !data.reply) {
            const badResp = JSON.stringify(data).slice(0, 300);
            console.error('sendMessage: unexpected response format:', badResp);
            appendError(`Chat endpoint returned unexpected format:\n${badResp}`);
            return;
        }

        if (data.conversation_id) {
            convIdInput.value = data.conversation_id;
            const modelIdInput = document.getElementById('current-model-id');
            modelIdInput.value = data.model_id;

            if (!conversationId) {
                headerInfo.innerText = "New Conversation";
            } else {
                headerInfo.innerText = `Conversation: ${data.conversation_id.slice(0,8)}`;
            }
        }

        // Update activePath from the response's selected_path_variants.
        if (Array.isArray(data.selected_path_variants)) {
            activePath.length = 0;
            activePath.push(...data.selected_path_variants.map(pair => pair[0]));
        } else {
            activePath.push(data.user_message_id);
            activePath.push(data.assistant_message_id);
        }

        // Store message metadata for lookup.
        messageById[data.user_message_id] = {
            id: data.user_message_id,
            role: 'user',
            content: text,
            variant: data.user_variant || 1,
            parent_id: parentId,
        };
        messageById[data.assistant_message_id] = {
            id: data.assistant_message_id,
            role: 'assistant',
            content: data.reply,
            variant: data.assistant_variant || 1,
            parent_id: data.user_message_id,
        };

        // Rebuild tree before any code reads childrenByParent.
        buildTree();

        // Create user bubble with real server-assigned ID.
        const userIdx = activePath.indexOf(data.user_message_id);
        appendMessage('user', text, data.user_message_id, messageById[data.user_message_id].variant, userIdx >= 0 ? userIdx : activePath.length - 2, true, countBranches(data.user_message_id));

        // Create assistant bubble with real server-assigned ID.
        const assistantIdx = activePath.indexOf(data.assistant_message_id);
        appendMessage('assistant', data.reply, data.assistant_message_id, messageById[data.assistant_message_id].variant, assistantIdx >= 0 ? assistantIdx : activePath.length - 1, true, countBranches(data.assistant_message_id));

        // Re-render.
        renderTree();

        // Refresh sidebar in case a new conversation was created
        if (!conversationId) {
            window.fetchConversations();
        }
    } catch (err) {
        appendError(`Error connecting to backend:\n${err.message}`);
        console.error('sendMessage failed:', err);
    } finally {
        isSending.value = false;
    }
}

/**
 * Delete a message from the current conversation.
 * @param {string} messageId
 */
async function deleteMessage(messageId) {
    const convIdInput = document.getElementById('current-conversation-id');
    if (!convIdInput.value) return;

    if (!confirm('Delete this message?')) return;

    try {
        const response = await fetch(window.api(`/conversations/${convIdInput.value}/messages/${messageId}`), {
            method: 'DELETE',
        });
        if (response.ok) {
            // Backend deletes the message and all descendants, rebuilds selected_path.
            // Refresh the full conversation to sync frontend tree state.
            await showConversation(convIdInput.value, '');
        } else {
            let errMsg = `HTTP ${response.status}`;
            try {
                const errData = await response.json();
                errMsg = errData.details || errData.error || errMsg;
            } catch {
                errMsg = await response.text().then(t => t.trim() || errMsg);
            }
            appendError(`Failed to delete message:\n${errMsg}`);
        }
    } catch (err) {
        appendError(`Failed to delete message: ${err.message}`);
    }
}

/**
 * Edit a user message: prompt for new text, update messageById, re-render.
 * @param {string} messageId
 */
function editMessage(messageId) {
    const msg = messageById[messageId];
    if (!msg || msg.role !== 'user') return;

    const newText = prompt('Edit your message:', msg.content);
    if (newText === null || newText.trim() === '') return;

    msg.content = newText.trim();

    // Rebuild tree and re-render to reflect the change.
    buildTree();
    renderTree();
}

/**
 * Count total sibling branches for a message (same parent, same role).
 * @param {string} msgId
 * @returns {number}
 */
function countBranches(msgId) {
    const msg = messageById[msgId];
    if (!msg || !msg.parent_id) return 1;
    let count = 0;
    for (const m of Object.values(messageById)) {
        if (m.parent_id === msg.parent_id && m.role === msg.role) count++;
    }
    return count || 1;
}

window.showConversation = showConversation;
window.sendMessage = sendMessage;
window.deleteMessage = deleteMessage;
window.editMessage = editMessage;
