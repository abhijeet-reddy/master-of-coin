//! One made-up statement per layout. `|` stands cells apart and `¦` is a printed bar.

use super::pdf;
use lopdf::Document;
use master_of_coin_backend::services::statement::StatementBank;

pub const AMEX: [&str; 3] = [
    "
American Express Banking Corp.
Statement of Account
Prepared for|||Membership Number
A N OTHER|||XXXX-XXXXXX-00000
Statement Period From December 20 to January 19, 2026
Opening Balance Rs|New Credits Rs|New Debits Rs|Closing Balance Rs
5,000.00 - |5,120.00 +|1,24,470.50 =|1,24,350.50
Details|||Amount Rs
",
    "
Details|||Amount Rs
December18 PAPER LANE STATIONERS PUNE|||1,20,000.00
December29 PAYMENT RECEIVED. THANK YOU|||5,000.00
|||CR
January03 BLUE KETTLE CAFE PUNE|||470.50
January 11 CORNER BOOKS ONLINE|||4,000.00
REFERENCE 00000
January15 CORNER BOOKS ONLINE|||120.00
REFUND 00000|||CR
",
    "
Most Important Terms and Conditions
Illustration of how finance charges are worked out
January05 Purchase of a television|||15,000.00
January10 Part payment of the amount due|||2,000.00
CR
",
];

pub const HDFC: [&str; 1] = ["
HDFC Bank Credit Cards GSTIN: 00AAAAA0000A0A0
Statement Date 14 Dec, 2026
Billing Period 15 Nov, 2026 - 14 Dec, 2026
_
C12,000.00  C12,500.00 + C3,210.00 + C99.00 =
C2,809.00
Domestic Transactions
DATE & TIME|TRANSACTION DESCRIPTION|||AMOUNT
18/11/2026¦ 10:15 PAYMENT RECEIVED BY UPI|||+ C 12,000.00
20/11/2026¦ 21:40 BLUE KETTLE CAFE PUNE + 6|||C 210.00
GREEN BASKET GROCERS WITH A VERY LONG NAME
24/11/2026¦ 09:05 + 60|||C 3,000.00
25/11/2026¦ 11:00 CORNER BOOKS REFUND|||+ C 500.00
14/12/2026¦ 00:00 LATE FEE|||C 99.00
"];

pub const ICICI: [&str; 1] = ["
ICICI Bank Credit Card Statement
Pay within 18 days of the statement date 18 days at most
STATEMENT DATE
December 14, 2026 Offers on your card this month
Statement period : November 15, 2026 to December 14, 2026
Total Amount due Previous Balance Purchases / Charges Cash Advances Payments / Credits
= + + -
`3,810.00
`1,500.00 `4,310.00 `0.00 `2,000.00
Date SerNo. Transaction Details|||Amount (in`)
18/11/2026 10000000001 UPI Payment received 0|||2,000.00 CR
20/11/2026 10000000002 BLUE KETTLE CAFE PUNE IN 4|||210.00
24/11/2026 10000000003 SKYLINE AIRLINES DELHI IN 82|||4,100.00
"];

/// Nothing owed before: a zero has no `Dr` or `Cr`, and a limit is printed beside it.
pub const YES_FROM_ZERO: &str = "
YES BANK Credit Card Statement
Statement Date : 14/12/2026
Statement Period : 15/11/2026 To 14/12/2026
Previous Balance :
Rs. 90,000.00 Rs. 0.00
Current Purchases / Cash Advance & Other Charges :
Rs. 20,000.00 Rs. 330.00 Dr
Payment & Credits Received :
Rs. 0.00
Total Amount Due:
Rs. 330.00 Dr
Statement Details
21/11/2026 BLUE KETTLE CAFE PUNE - Ref No: 0000002 Dining|||330.00 Dr
";

pub const INDUSIND: [&str; 1] = ["
IndusInd Bank Credit Card Statement
Statement Date
14/12/2026
Previous Balance
1,500.00 DR
Total Outstanding
Credit Limit
1,260.50 DR
Date Transaction Details|||Amount (in Rs)
18/11/2026 PAYMENT THANK YOU PAYMENTS 0|||1,500.00 CR
20/11/2026 CORNER PHARMACY PUNE IN MEDICAL 12|||1,260.00 DR
21/11/2026 INTEREST ADJUSTMENT CHARGES 0|||.50 DR
"];

pub const SBI: [&str; 1] = ["
SBI Card Statement
ACCOUNT SUMMARY
Previous Balance Payments Purchases Fees Total Outstanding
5,000.00 5,000.00 6,879.50 118.00 6,997.50
TRANSACTIONS for Statement Period: 11 Nov 26 to 10 Dec 26
18 Nov 26 PAYMENT RECEIVED|||5,000.00 C
20 Nov 26 PAPER LANE STATIONERS PUNE IN|||1,499.00 D
28 Nov 26 SKYLINE AIRLINES DELHI IN|||5,380.50 D
10 Dec 26 LATE FEE|||100.00 D
IGST DB @ 18.00%|||18.00 D
"];

pub const YES: [&str; 1] = ["
YES BANK Credit Card Statement
Statement Date : 14/12/2026
Statement Period : 15/11/2026 To 14/12/2026
Previous Balance : Rs. 900.00 Dr
Current Purchases / Cash Advance & Other Charges :
Rs. 0.00 Rs. 1,330.00 Dr
Payment & Credits Received : Rs. 957.25 Cr
Total Amount Due:
Rs. 1,272.75 Dr
Statement Details
20/11/2026 PAYMENT RECEIVED - Ref No: 0000001|||900.00 Cr
21/11/2026 BLUE KETTLE CAFE PUNE - Ref No: 0000002 Dining|||330.00 Dr
GREEN BASKET GROCERS KORAMANGALA BRANCH - Ref No:
24/11/2026 0000003 Groceries|||1,000.00 Dr
25/11/2026 BLUE KETTLE CAFE REFUND - Ref No: 0000004|||50.00 Cr
REVERSAL OF A MARKUP FEE ON A PURCHASE ABROAD - Ref No:
26/11/2026|||7.25 Cr
XX000005
"];

/// The dates are below their label, on a line with other figures.
pub const YES_PERIOD_BELOW: &str = "Statement Period: Credit Limit:\n15/11/2026 To 14/12/2026 Rs. 9,000.00 Current Purchases / Cash Advance & Other Charges :";

/// Two pages. Descriptions stand around the line with the date, and headings hold tabs.
pub const AXIS_ACCOUNT: [&str; 2] = [
    "
AXIS BANK
Call 1800 000 0000 about your account 000000009999
Statement of Axis Account No : 000000001234 for the period (From : 01-12-2026 To : 31-12-2026)

Date\tTransaction\tDetails\tChq\tNo.|Withdrawal|Deposits|Balance
Opening\tBalance|||10,000.00

01-12-2026 UPI/P2M/BLUE KETTLE CAFE|250.00||9,750.00

NEFT/GREEN BASKET GROCERS
03-12-2026 REFUND OF AN ORDER||1,200.00|10,950.00
PLACED IN NOVEMBER

05-12-2026 CORNER BOOKS INR 1,200.00 000123|1,200.00||9,750.00
SECOND LINE OF THE SAME ROW


Registered office: 1 Example Road
Page 1 of 2
",
    "
AXIS BANK
Date\tTransaction\tDetails\tChq\tNo.|Withdrawal|Deposits|Balance

31-12-2026 INTEREST||12.50|9,762.50

Closing\tBalance|||9,762.50
Total|1,450.00|1,212.50
Rates from 01-12-2026 on savings 10,000.00 2.50
01-12-2026 to 31-12-2026 1,000.00 2.50
",
];

pub const AXIS_ACCOUNT_EMPTY: &str = "
AXIS BANK
Statement of Axis Account No : 000000001234 for the period (From : 01-12-2026 To : 31-12-2026)
Date\tTransaction\tDetails\tChq\tNo.|Withdrawal|Deposits|Balance
Opening\tBalance|||9,762.50
Closing\tBalance|||9,762.50
Total|0.00|0.00
";

/// Both amounts on every row, and the rest of a narration on the lines below. The bank's name
/// is a picture, so it isn't in the text.
pub const HDFC_ACCOUNT: [&str; 2] = [
    "
Savings Account Details
Account Number : 00000000005678
RTGS/NEFT IFSC : HDFC0000000
Statement From : 01/12/2026 To : 31/12/2026
Opening Balance : 5,000.00
Txn Date Narration|Withdrawals|Deposits|Closing Balance
02/12/2026 UPI-BLUE KETTLE CAFE-CAFE@EXAMPLE|300.00|0.00|4,700.00
0000000001-UPI Value Dt
02/12/2026 REF 0000000001
05/12/2026 NEFT CR-PAPER LANE STATIONERS|0.00|40,000.00|44,700.00
SALARY DECEMBER (Value Dt 04/12/2026)
06/12/2026 ATM WITHDRAWAL|2,000.00|0.00|42,700.00


Page 1 of 2
",
    "
Account Number : 00000000005678
Opening Balance : 5,000.00
Txn Date Narration|Withdrawals|Deposits|Closing Balance
20/12/2026 CORNER PHARMACY|700.00|0.00|42,000.00
Closing Balance : 42,000.00
",
];

/// Two accounts, and a list of deposits that are not transactions.
pub const ICICI_ACCOUNTS: [&str; 2] = [
    "
ICICI Bank
Statement of Transactions in Savings Account XXXXXXXX1234 in INR for the period December 01, 2026 - December 31, 2026
DATE MODE PARTICULARS|DEPOSITS|WITHDRAWALS|BALANCE
01-12-2026 B/F|||2,000.00

UPI/BLUE KETTLE CAFE/CAFE@EXAMPLE
03-12-2026||150.00|1,850.00
/LUNCH/0000000001

NEFT-PAPER LANE STATIONERS
10-12-2026 SALARY|30,000.00||31,850.00


Page 1 of 2
",
    "
ICICI Bank
DATE MODE PARTICULARS|DEPOSITS|WITHDRAWALS|BALANCE
01-12-2026 B/F|||31,850.00

15-12-2026 CMS CORNER PHARMACY||850.00|31,000.00
Total:|30,000.00|1,000.00|31,000.00

Statement of Transactions in Savings Account XXXXXXXX5678 in INR for the period December 01, 2026 - December 31, 2026
DATE MODE PARTICULARS|DEPOSITS|WITHDRAWALS|BALANCE
01-12-2026 B/F|||500.00

30-12-2026 INTEREST|4.00||504.00
Total:|4.00|0.00|504.00

FIXED DEPOSITS
DEPOSIT NO. OPEN DATE|AMOUNT|RATE|BALANCE
01-06-2026 000000000001|10,000.00|6.50|10,000.00
",
];

/// One account with a total on every page. Only the first page says what it opened with.
pub const ICICI_PAGE_TOTALS: [&str; 2] = [
    "
ICICI Bank
Statement of Transactions in Savings Account 000000001234 in INR for the period December 01, 2026 - December 31, 2026
DATE MODE PARTICULARS|DEPOSITS|WITHDRAWALS|BALANCE
01-12-2026 B/F|||2,000.00

03-12-2026 BLUE KETTLE CAFE||150.00|1,850.00

10-12-2026 SALARY|30,000.00||31,850.00
Total:|30,000.00|150.00|31,850.00

Page 1 of 2
",
    "
ICICI Bank
Statement of Transactions in Savings Account 000000001234 in INR for the period December 01, 2026 - December 31, 2026
DATE MODE PARTICULARS|DEPOSITS|WITHDRAWALS|BALANCE

15-12-2026 CORNER PHARMACY||850.00|31,000.00

20-12-2026 CORNER BOOKS REFUND|40.00||31,040.00
Total:|40.00|850.00|31,040.00
",
];

/// Rows without extra space between them. A date stands in the middle of its description, which
/// is between two lines when there are two.
pub const ICICI_CLOSE_ROWS: &str = "
ICICI Bank
Statement of Transactions in Savings Account 000000001234 in INR for the period December 01, 2026 - December 31, 2026
DATE MODE PARTICULARS|DEPOSITS|WITHDRAWALS|BALANCE
01-12-2026 B/F|||2,000.00

UPI/GREEN BASKET/BASKET@EXAMPLE
03-12-2026 /ORDER/Example Bank||150.00|1,850.00
/REF000000A1/
UPI/PAPER LANE/LANE@EXAMPLE
~10-12-2026|30,000.00||31,850.00
~/REF000000B2/
12-12-2026 ATM WITHDRAWAL||850.00|31,000.00
UPI/CORNER PHARMACY
15-12-2026 /MEDICINE||100.00|30,900.00
/REF000000C3/
Total:|30,000.00|1,100.00|30,900.00
";

pub fn of(bank: StatementBank) -> Document {
    pdf::pages(match bank {
        StatementBank::AmexIndia => &AMEX,
        StatementBank::AxisAccount => &AXIS_ACCOUNT,
        StatementBank::Hdfc => &HDFC,
        StatementBank::HdfcAccount => &HDFC_ACCOUNT,
        StatementBank::Icici => &ICICI,
        StatementBank::IciciAccount => &ICICI_ACCOUNTS,
        StatementBank::Indusind => &INDUSIND,
        StatementBank::SbiCard => &SBI,
        StatementBank::YesBank => &YES,
    })
}
