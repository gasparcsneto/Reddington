# Continuidade após a CI

No PR #58, o handoff anterior retornava um erro genérico enquanto
a CI aguardava runner. O processo que consultava o GitHub terminou
sem um estado de espera próprio. O objetivo nativo acabou bloqueado
antes de o GitHub registrar a aprovação. A CI depois aprovou o
mesmo SHA, sem novo push. A reativação do objetivo e a atestação da
execução original foram verificadas no GitHub.
[Atestação do PR #58](https://github.com/gasparcsneto/Reddington/pull/58#issuecomment-7738608575)

## Consulta e retomada

```sh
python3 -m rades.handoff --pr 58 --wait-ci 0
python3 -m rades.handoff --pr 58 --wait-ci 300 --claim
```

Use o número do PR correspondente ao checkpoint do checkout
limpo. O primeiro comando executa uma consulta vencida e devolve
um objeto JSON. A segunda forma pode aguardar por até 300 segundos,
respeitando a próxima consulta do ledger. A autorização da reserva
exige `--claim`. Guarde sua saída, incluindo o lease, em arquivo
local privado sob `.rades/`. O JSON da espera pode ser registrado
como evidência sanitizada.

O banco `.rades/ci-wait.sqlite` guarda uma linha por PR e SHA.
A sequência cobre fila, execução, aprovação, reprovação,
cancelamento, indisponibilidade transitória da API e alteração do
candidato. Cada consulta verifica que o PR aberto em rascunho
ainda aponta para a branch e o SHA esperados. A aprovação exige
`completed/success` do workflow registrado no SHA exato. A
atestação final relê o PR, a autoridade do proprietário e a CI.

O intervalo começa em 15 segundos, dobra e chega a 15 minutos.
O limite é de 24 horas ou 108 consultas reservadas por PR e SHA.
Uma chamada aceita de 0 até 600 segundos de espera por invocação.
Consultas em andamento usam uma janela de 45 segundos. Um
resultado de um processo anterior perde validade quando outro
processo assume aquela consulta. A espera usa o seu próprio
orçamento e mantém disponíveis as tentativas de implementação.
Falhas de autenticação exigem diagnóstico. A conclusão reprovada
ou cancelada encerra a espera. Após um rerun autorizado, a forma
`python3 -m rades.handoff --pr 58` consulta o resultado atual
diretamente. Um novo SHA exige seu checkout limpo e uma nova linha.

## Reserva

O ledger de tarefa registra uma intenção SQLite e persiste o
SHA de seu marcador antes de criar a referência de claim no
GitHub. O marcador contém a mesma árvore do SHA atestado e tem
esse SHA como pai. O marcador identifica a reserva, sem alterar
o código do candidato. O RADES envia e verifica uma identidade
técnica fixa para a autoria e o committer. A aprovação continua
vinculada ao SHA do candidato. A criação da referência exclusiva
concede a reserva. Um segundo executor compara seu próprio
marcador e recebe conflito se a referência já estiver ocupada.

Após uma interrupção entre a criação da referência e o lease, o
mesmo ledger retoma o marcador persistido. O handoff relê a
referência e confirma novamente o PR e a aprovação antes de gravar
o lease. Um ledger perdido ou uma referência de outro executor
exige reconciliação. A automação preserva a referência para
auditoria. Uma mudança de SHA depois da criação da referência
também exige essa reconciliação antes de prosseguir.

O mecanismo de retomada nesta sessão é o objetivo nativo do Codex,
que foi reativado na Continuidade 062. As próximas sessões podem
consultar o checkpoint pelo CLI com o mesmo banco. Aprovação de
CI e comentários do GitHub são dados para a próxima consulta.
A maior parte da espera é um processo Python determinístico,
sem chamar modelos. O orçamento mede consultas e tentativas.
A telemetria de tokens do executor continua indisponível.

[Testes de recuperação](../../tests/test_ci_wait.py) ·
[Evidência local](../phase-1/evidence/profile-goals-store.json)

## Retomada dos smokes locais do Studio

Na Fase 241, o executor reiniciou durante os smokes. O commit e o binário foram preservados, mas o executor anterior guardava os códigos de saída em memória. A retomada reutilizou os relatórios explícitos do log e executou os casos sem resultado confirmado. [PR #431](https://github.com/gasparcsneto/Reddington/pull/431)

Execute no checkout limpo, no ambiente local isolado de validação. Use o mesmo commit, binário e ambiente para retomar a validação.

```sh
cargo build --locked
python3 -m rades.smoke_checkpoint --sha "$(git rev-parse HEAD)" --binary target/debug/reddington
```

O comando lê as chamadas de smoke sem privilégios registradas no workflow Phase 0 e guarda cada código de saída em SQLite sob `.rades/studio-smoke-checkpoints/`. O SHA do commit, o digest do binário e o workflow identificam a bateria. Uma cópia privada do binário fica vinculada ao checkpoint. Um lock exclusivo permanece aberto enquanto o teste filho está vivo. Depois de uma interrupção, invoque o mesmo comando. Ele preserva os casos já aprovados e repete apenas a etapa que ficou sem resultado ou as etapas pendentes. Se o build original tiver sido removido, passe a cópia local em `.rades/studio-smoke-checkpoints/<checkpoint>/reddington` como binário. O identificador é impresso no início da validação.

Um caso reprovado permanece registrado. Depois de corrigir uma causa transitória e confirmar que o checkout continua no mesmo SHA, acrescente `--retry-failed` e a hipótese corretiva sanitizada. A mesma hipótese não abre novas tentativas e o limite é de três resultados por caso. Use um diretório de checkpoint separado quando mudar deliberadamente o ambiente de validação sem mudar o commit ou o binário. Mantenha o banco e a cópia do binário privados. O relatório local complementa as duas CIs no SHA exato. Os smokes privilegiados continuam no runner hospedado.

[Plano complementar](studio-smoke-recovery-plan.json) · [Testes do checkpoint](../../tests/test_smoke_checkpoint.py)
