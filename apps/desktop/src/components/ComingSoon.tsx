/** 未完成功能的统一说明：标明开发中，并列出以后能做什么。 */
export function ComingSoon({ title, plans }: { title: string; plans: string[] }) {
  return (
    <section className="pl-app-soon">
      <h2>
        {title} <span className="pl-app-tag">开发中</span>
      </h2>
      <p>完成后可以：</p>
      <ul>
        {plans.map((plan) => (
          <li key={plan}>{plan}</li>
        ))}
      </ul>
    </section>
  );
}
