# Concessões e caixa de rotinas no Studio

No painel **Routines**, abra uma rotina e escolha **Local delivery**.
A seção mostra a última geração da concessão. Uma concessão pode
estar ativa, revogada ou revogada na cópia de backup.

1. Com a entrega desativada ou revogada, selecione **Scheduled
   occurrences** ou **Scheduled and recovered occurrences**.
2. Use **Review delivery authorization** para conferir a política
   e o destino fixo, **Local inbox for this profile**. **Authorize
   delivery** confirma a revisão exibida. Voltar da revisão
   descarta a confirmação sem alterar a concessão.
3. Com a entrega ativa, **Revoke delivery** encerra a geração
   exibida. A caixa conserva itens já publicados. Se outra sessão
   mudou a concessão, o Studio carrega a geração atual e pede nova
   revisão antes de executar um comando. Se o estado não puder ser
   confirmado, **Refresh delivery** recarrega a autoridade antes de
   liberar os comandos.
4. Abra **Local routine inbox** para consultar as entregas do seu
   perfil, dez por página. Cada item mostra a chave da rotina, o
   tipo e os horários UTC agendado e publicado. **Refresh inbox**
   recarrega a primeira página.

O painel conserva a separação por perfil e limpa as concessões e
os itens no logout. Se outra leitura estiver em andamento, abrir
a caixa ou a concessão agenda a consulta local para o final daquela
leitura. As respostas de uma sessão encerrada são descartadas.
[API autenticada](profile-routines-delivery-api.md) ·
[Supervisor](profile-routines-delivery-runtime.md)

## Validação

O teste Chromium usa o servidor Rust e SQLite em loopback, em
1440 × 900 e 390 × 844, com fuso de navegador America/Sao_Paulo.
Ele verifica a revisão por teclado, o destino apresentado, ausência
de escrita antes de confirmar, conflito, revogação, nova concessão,
paginação da caixa e isolamento após logout. As concessões do
teste são registradas pela API real. Os itens necessários para
controlar a quantidade das páginas são fixtures SQLite. O teste
de processo da API verifica separadamente a publicação real.

O próximo incremento especifica a admissão de workflows locais
por agenda UTC. O contrato começará com workflows puros e testes
de vinculação de versão, autorização, idempotência e recuperação.
[Teste Chromium](../../tests/studio_profile_routine_delivery_smoke.py) ·
[Evidência](evidence/studio-profile-routine-delivery.json) ·
[Checkpoint](../rades/studio-profile-routine-delivery-state.json)
