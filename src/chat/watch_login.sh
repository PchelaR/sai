docker exec "$1" tmux capture-pane -p -J -t "$2" 2>/dev/null || true
