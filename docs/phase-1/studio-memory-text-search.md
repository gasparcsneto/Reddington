# Busca de memória no Studio

O painel **Profile memory** mostra o escopo antes da busca. Um login de
perfil usa o próprio escopo. Um operador pode escolher um perfil. O
campo **Search notes** envia o termo literal à API autenticada. O Studio
lista chaves e horários em UTC, incluindo prazo quando informado. **More
results** usa o cursor da página anterior e acrescenta os resultados à
lista. Ao abrir uma chave por teclado, o editor solicita o valor na rota
de leitura direta e usa a política de retenção retornada nessa leitura.
[API](profile-memory-text-search-api.md) · [Studio](../../web/editor.js)

Trocar o perfil limpa o termo e o rascunho de memória. Alterar o termo
limpa resultados e cursor. Nessas mudanças, o Studio cancela a requisição
anterior e verifica se a resposta ainda pertence à busca corrente antes
de atualizar a tela. O painel anuncia progresso e ausência de resultados.
O foco vai para o primeiro item da página recebida quando o usuário
permanece no controle que iniciou a busca.

## Verificação

Após `cargo build --locked`, execute `python3 tests/studio_memory_search_smoke.py`
com Playwright e Chromium. O ensaio usa Reddington HTTP, SQLite temporário,
contas sintéticas e um navegador em `America/Sao_Paulo`. Em 1440 × 900 e
390 × 844, verifica teclado, foco, cursor, prazo UTC, leitura explícita
do valor, perfil de operador e login de perfil. Um interceptor retém uma
resposta real já recebida e a entrega depois que o termo ou o perfil
mudou. O ensaio também verifica o caminho legado com a busca oculta e o
editor de memória disponível. A execução do Chromium é local. A CI roda
as suítes Rust, Python e HTTP.
[Ensaio](../../tests/studio_memory_search_smoke.py) ·
[Evidências](evidence/studio-memory-text-search.json)
