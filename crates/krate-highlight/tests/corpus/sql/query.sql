SELECT u.id, COUNT(*) AS n FROM users u
LEFT JOIN orders o ON o.user_id = u.id
WHERE u.created_at > '2026-01-01' AND u.name LIKE 'a%' -- recent
GROUP BY u.id HAVING COUNT(*) > 2 ORDER BY n DESC;
