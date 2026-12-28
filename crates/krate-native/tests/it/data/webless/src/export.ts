import { supports } from '@krate/app/app';
import { printToPdf } from '@krate/app/page';
import { writeFile, writeText } from '@krate/app/fs';

export async function saveReport(summary: string) {
  if (await supports('page.printToPdf')) {
    await writeFile('report.pdf', await printToPdf());
    return 'report.pdf';
  }
  await writeText('report.txt', summary);
  return 'report.txt';
}
