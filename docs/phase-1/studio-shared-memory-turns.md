# Turnos de memória compartilhada no Studio

Para uma conta com compartilhamento habilitado, o catálogo **Received notes**
oferece **Use … in local turn** quando a concessão permite turnos e o provedor
selecionado oferece contexto local com guard. O botão seleciona a referência
para o próximo envio e mostra origem, chave e prazo. A seleção usa os
metadados do catálogo. O valor chega ao modelo apenas pela admissão da API.
O turno compartilhado usa seu próprio endpoint e um `grant_id` explícito.
As configurações de memória e skill privadas reaparecem após o envio ou
ao limpar a seleção.
[API](shared-memory-local-turns.md) · [Editor](../../web/editor.js)

O texto do modelo chega pelo stream. **Cancel prompt** encerra a conexão.
O tipo **Shared-memory turn** e a chave da requisição permitem consultar
o recibo em outra sessão do mesmo destinatário. O recibo mostra origem,
revisão, concessão, prazo efetivo, estado e uso disponível. Consultá-lo
limpa a área de resposta transitória. Uma revogação antes do envio impede
a admissão e mantém o erro visível. O Studio limpa a seleção após a tentativa
para que uma nova utilização exija uma escolha explícita.

## Verificação

Após `cargo build --locked`, execute `python3 tests/studio_shared_turn_smoke.py`
com Playwright e Chromium em namespace de rede isolado. A opção `--real`
usa o arquivo llama.cpp e o GGUF fixados por hash, via
`REDDINGTON_TEST_LLAMA_ARCHIVE` e `REDDINGTON_TEST_GGUF`. O ensaio usa a API
real nos viewports 1440 × 900 e 390 × 844. Verifica seleção por teclado,
streaming, cancelamento após o primeiro fragmento, revogação antes da
admissão e recuperação de recibo sem texto. Uma segunda conta no mesmo
perfil recebe `404` para o recibo do destinatário.
[Ensaio](../../tests/studio_shared_turn_smoke.py) ·
[Evidências](evidence/studio-shared-memory-turns.json) ·
[Checkpoint](../rades/studio-shared-memory-turn-state.json)
