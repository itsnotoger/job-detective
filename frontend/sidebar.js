/**
 * Sidebar management: toggle visibility, fetch and render conversation list.
 */


const { sidebarVisible } = state;

/**
 * Toggle sidebar visibility.
 */
function toggleSidebar() {
    const sidebar = document.getElementById('sidebar');
    const toggleBtn = document.getElementById('toggle-sidebar');
    sidebarVisible.value = !sidebarVisible.value;
    sidebar.style.display = sidebarVisible.value ? '' : 'none';
    toggleBtn.style.display = sidebarVisible.value ? 'none' : 'block';
}

/**
 * Register the callback for when a sidebar conversation item is clicked.
 * Breaks the circular dependency between sidebar.js and conversation.js.
 */
let onConversationSelected = null;
function setOnConversationSelected(fn) { onConversationSelected = fn; }
window.setOnConversationSelected = setOnConversationSelected;

/**
 * Fetch conversations from the backend and render the sidebar list.
 */
async function fetchConversations() {
    const listEl = document.getElementById('sidebar-list');
    const convIdInput = document.getElementById('current-conversation-id');
    try {
        const response = await fetch(api('/conversations'));
        if (!response.ok) {
            let errMsg = `HTTP ${response.status}`;
            try {
                const errData = await response.json();
                errMsg = errData.details || errData.error || errMsg;
            } catch {
                errMsg = await response.text().then(t => t.trim() || errMsg);
            }
            listEl.innerHTML = `<li class="empty" style="color:#dc2626">Conversations: ${escapeHtml(errMsg)}</li>`;
            console.error('fetchConversations failed:', errMsg);
            return;
        }
        const data = await response.json();
        if (!Array.isArray(data) || data.length === 0) {
            listEl.innerHTML = '<li class="empty">No conversations yet</li>';
            return;
        }
        listEl.innerHTML = '';
        data.forEach(conv => {
            const li = document.createElement('li');
            const title = conv.title && conv.title.trim() ? conv.title : 'Untitled';
            li.innerHTML = `<span class="conv-title">${escapeHtml(title)}</span>`;
            li.title = title;
            li.dataset.convId = conv.id;
            li.onclick = () => {
                if (onConversationSelected) {
                    onConversationSelected(conv.id, conv.model_id || '');
                }
            };
            if (String(conv.id) === convIdInput.value) {
                li.classList.add('active');
            }
            listEl.appendChild(li);
        });
    } catch (err) {
        listEl.innerHTML = `<li class="empty" style="color:#dc2626">Conversations: ${escapeHtml(err.message || 'Unknown error')}</li>`;
        console.error('fetchConversations failed:', err);
    }
}

window.toggleSidebar = toggleSidebar;
window.fetchConversations = fetchConversations;
