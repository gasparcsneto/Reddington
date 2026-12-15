# Retenção de memória no Studio

O painel **Profile memory** mostra o perfil e a chave de destino. A
troca de perfil ou chave limpa a nota, o prazo exibido e o rascunho.
Um perfil autenticado usa o próprio escopo. Um operador pode trocar
de perfil. O botão **Load memory** consulta a nota ativa pelo mesmo
endpoint autenticado e informa quando a chave está sem nota ativa.

O editor distingue o prazo armazenado da política a gravar. A data
informada e exibida usa UTC. Após carregar uma nota com prazo, salvar o
valor reenvia o mesmo instante absoluto, com precisão de milissegundos.
**Remove expiry** remove a data de uma nota. **Keep current policy**
omite a política no PUT. O caminho legado continua disponível com
gravação somente do valor. O recibo de inferência exibe o prazo registrado
na admissão quando o modelo recebeu uma referência de memória com prazo.
[API e política de retenção](profile-memory-retention-api.md) ·
[Editor](../../web/editor.js)

## Verificação

Após `cargo build --locked`, execute `python3 tests/studio_memory_retention_smoke.py`
com Playwright e Chromium. O ensaio usa um banco temporário por viewport,
contas sintéticas e um servidor em loopback. Ele confere navegação por
teclado, ida e volta de um prazo UTC em um navegador no fuso de São Paulo,
edição em nova sessão, remoção de prazo, nota ausente, troca de perfil e
ausência de rolagem horizontal. É uma validação do Studio com a API real
em viewport de smartphone. O ensaio é executado localmente com Chromium,
e a CI do repositório roda as suítes automatizadas de Rust, Python e HTTP.
[Ensaio](../../tests/studio_memory_retention_smoke.py) ·
[Evidência](evidence/studio-memory-retention.json)
